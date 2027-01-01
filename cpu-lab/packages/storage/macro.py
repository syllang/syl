"""sylc extern-model v1. RAM and registered outputs start entirely unknown."""
import json
import sys

memory = [['xxxxxxxx']*4 for _ in range(16)]
q = ['x'*32]*2
for seq, line in enumerate(sys.stdin):
    request = json.loads(line)
    op = request['op']
    if request['version'] != 1 or request['seq'] != seq:
        raise ValueError("bad model protocol")
    outputs = {}
    if not seq:
        if op != 'init' or request['role'] != 'extern' or request['module'][-1] != 'Sdp16x32x2':
            raise ValueError("expected Sdp16x32x2 initialization")
        widths = {name: port['width'] for name, port in request['ports'].items()}
        if widths != dict(clk=1, we=1, wa=4, wd=32, mask=4, re=2, ra=8, q=64):
            raise ValueError(widths)
    elif op == 'eval':
        if request['clock_changes'].get('clk') == {'from': '0', 'to': '1'}:
            p = request['inputs']
            if set(p['we']+p['re']) - set('01'):
                raise ValueError("drive known write/read enables")
            for i in range(2):
                if p['re'][1-i] == '1':
                    addr = int(p['ra'][4*(1-i):4*(2-i)], 2)
                    q[i] = ''.join(reversed(memory[addr]))
            if p['we'] == '1':
                word = memory[int(p['wa'], 2)]
                for i, enable in enumerate(reversed(p['mask'])):
                    if enable == '1':
                        word[i] = p['wd'][8*(3-i):8*(4-i)]
                    elif enable != '0':
                        raise ValueError("drive known byte enables")
        outputs['q'] = q[1] + q[0]
    elif op != 'finish':
        raise ValueError(op)
    print(json.dumps(dict(version=1, seq=seq, outputs=outputs)), flush=True)
    if op == 'finish':
        break
