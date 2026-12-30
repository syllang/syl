"""Rebuild the two fixed limi inputs without modifying the upstream checkout."""
import argparse
import hashlib
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent
REVISION = 'edf477ab351a471cc0e5e1f3272b2551a2f4f9df'
INPUTS = 'cf4dc5d40f0906c0bf875fc311df61222e92fddaefacce5ae2c9f486eedb05c3'


def digest(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()


def verify(source):
    files = [source / name for name in ('build.sbt', 'build.sc', 'soc/UartAxiController.v',
                                         'test/scala/GoldenModel.scala')]
    files.extend((source / 'hw').rglob('*.scala'))
    files.extend((source / 'soc').glob('CoreNSCSCC.v*'))
    h = hashlib.sha256()
    for file in sorted(files):
        h.update(file.relative_to(source).as_posix().encode() + b'\0')
        h.update(bytes.fromhex(digest(file)))
    if h.hexdigest() != INPUTS:
        raise ValueError(f'limi {REVISION} input digest mismatch: {h.hexdigest()}')


def classpath(cache):
    jars = []
    cache.mkdir(exist_ok=True, parents=True)
    for line in (ROOT / 'jars.lock').read_text().splitlines():
        hashcode, path = line.split()
        jar = cache / Path(path).name
        if not jar.exists():
            with tempfile.NamedTemporaryFile(dir=cache) as tmp:
                subprocess.run(['curl', '-fsSL', '--retry', '3', '-o', tmp.name,
                                'https://repo.maven.apache.org/maven2/' + path], check=True)
                if digest(Path(tmp.name)) != hashcode:
                    raise ValueError(f'bad download {path}')
                shutil.copyfile(tmp.name, jar)
        if digest(jar) != hashcode:
            raise ValueError(f'bad cached JAR {jar}')
        jars.append(jar)
    return jars


def adapt(path):
    # 1.12.0 names the legacy pipeline Stage method isFireing. Other
    # objects with an isFiring member (DCache and ROB diagnostics) stay intact.
    text = path.read_text()
    if path.name != 'DCache.scala':
        text = re.sub(r'\b(?!writeA\b|writeB\b)(\w+)\.isFiring\b', r'\1.isFireing', text)
    if path.name == 'RegFile.scala':
        text = text.replace('import org.scalatest.funsuite.AnyFunSuite\n', '')
        text = text.replace('import spinal.tester.SpinalSimFunSuite\n', '')
    if path.name == 'Framework.scala':
        text = text.replace("input: Any): Seq[Any] = input match {", """input: Any): Seq[Any] = input match {
    case null => Seq("n/a")
    case n: Int => Seq(n.toString)
    case c: Char => Seq(c.toString)""")
        # Lock loads iff the retain count is zero (spinal/core/fiber/Misc.scala).
        text = text.replace('earlyLock.numRetains == 0', 'earlyLock.isLoaded')
        text = text.replace('lateLock.numRetains > 0', '!lateLock.isLoaded')
        text = text.replace('lateLock.numRetains == 0', 'lateLock.isLoaded')
        text = text.replace('.numRetains', '.isLoaded').replace(')(loc)', ')')
    if path.name == 'Uop.scala':
        # A default followed by a switch covering all four enum values.
        text = text.replace('    resultBE := 0\n', '    resultBE := 0\n    resultBE.allowOverride\n')
    if path.name in ('SimpleFreeList.scala', 'ReorderBufferPipeline.scala'):
        text = re.sub(r'(L"(?:\[ROB_ASSERT\]|FATAL ERROR:).*") :\+$', r'\1 ++', text, flags=re.M)
        text = text.replace('idx_A=${i}, idx_B=${j}', 'idx_A=${i.toString}, idx_B=${j.toString}')
    if path.name == "PhysicalRegFile.scala":
        text = text.replace("detected between \" :+", "detected between \" ++")
    return text


def regenerate(source, work, cache):
    verify(source)
    work = work.resolve()
    if (work.parent / 'parallax-soc').exists():
        raise ValueError('Use an isolated directory. Upstream copies its output to ../parallax-soc.')
    if work.exists() and any(work.iterdir()):
        raise ValueError('Use a fresh rebuild directory')
    jars = classpath(cache.resolve())
    plugin = next(j for j in jars if 'idsl-plugin' in j.name)
    (work / 'classes').mkdir(parents=True)
    files = []
    for src in sorted((source / 'hw').rglob('*.scala')):
        path = src.relative_to(source)
        (work / path.parent).mkdir(exist_ok=True, parents=True)
        (work / path).write_text(adapt(src))
        files.append(str(path))

    java = ['java', '-XX:ActiveProcessorCount=2', '-Xmx2G', '-cp',
            ':'.join(map(str, jars)) + ':classes']
    commands = {
        'compile': java + ['scala.tools.nsc.Main', '-usejavacp', f'-Xplugin:{plugin}',
                           '-d', 'classes'] + files,
        'generate': java + ['parallax.CoreNSCSCCGen']
    }
    for step, command in commands.items():
        with (work / (step + '.log')).open('w') as log:
            result = subprocess.run(command, cwd=work, stdout=log, stderr=subprocess.STDOUT)
            if result.returncode:
                raise RuntimeError(f'{step} failed, see {log.name}')
    return work / 'soc'


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--limi', type=Path, required=True)
    parser.add_argument('--work', type=Path, required=True)
    parser.add_argument('--cache', type=Path, required=True)
    args = parser.parse_args()
    print(regenerate(args.limi, args.work, args.cache))
