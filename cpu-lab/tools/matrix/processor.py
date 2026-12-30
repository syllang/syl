"""Raw test images and independently checked CPU observations."""

from sim import check, digest, known


def program(host):
    if host == 'V0':
        # First pair then product, independent younger add, dependent add and byte carry.
        return [0x00300093, 0x00400113, 0x022081b3, 0x0ff00293, 0x00118233, 0x00100313,
                0x0012838b, 0x0022840b, 0x0012990b, 0x0020a48b, 0x0220a50b, 0x0020a58b]
    return [0x02800c01, 0x02801002, 0x001c0823, 0x0283fc05, 0x00100464, 0x02800406,
            0xfc0004a7, 0xfc0008a8, 0xfc0084b2, 0x50000800, 0xfc010830,
            0xfc010829, 0xfc01882a, 0xfc01082b]


def cpu_driver(host):
    words = program(host)
    count = len(words) - int(host == 'P0')
    yield {'rst': 1}
    index = retired = stall = 0
    tail = late = None
    flushed = False
    for cycle in range(1, 300):
        pins = dict(cmd_ready0=int(stall >= 2), cmd_ready1=1,
                    respond0=int(late is not None and cycle >= late), respond1=1)
        if host == 'V0':
            pins.update(wb_ready=1)
            if index == 10 and not flushed:
                pins.update(flush=1)
                index = 9
                flushed = True
        else:
            pins.update(advance=1)
        for lane in (0, 1):
            i = index + lane
            # Empty the two-entry issue window before testing ADD4 in both lanes.
            valid = i < len(words) and not (host == 'V0' and i >= 6 and retired < 6)
            pins[('v' if host == 'V0' else 'valid') + str(lane)] = int(valid)
            pins[f'pc{lane}'] = i*4
            pins[f'insn{lane}'] = words[i] if valid else 0
        if tail is not None:
            pins['local_reset0'] = int(cycle == tail+1)
        row = yield pins
        p = row['pre']
        if p.get('cmd_valid0'):
            if not pins['cmd_ready0']:
                stall += 1
            elif late is None:
                late = cycle + 3
        if host == 'V0':
            index += p['take0'] + p['take1']
            retired += p['retire']
        else:
            index += sum(p[f'ready{i}'] and pins[f'valid{i}'] for i in (0, 1))
            if p['redirect']:
                index = p['target'] // 4
            retired += p['commit0'] + p['commit1']
        if retired == count and tail is None:
            tail = cycle
        if tail is not None and cycle >= tail+4:
            return
    raise TimeoutError(('retire', index, retired))


def architecture(host, trace):
    import events
    order = 0
    for row in trace:
        cycle, p = row['cycle'], row['pre']
        arch = []
        if cycle:
            if host == 'V0':
                known(cycle, p, 'retire', 'trap')
                check(not p['trap'], 'unexpected-trap', cycle)
                if p['retire']:
                    known(cycle, p, 'token', 'pc', 'insn', 'rd', 'data')
                    arch.append(events.commit(0, order, str(p['token']), p['pc'], p['insn'],
                                              p['pc']+4, gpr=[p['rd'], p['data']] if p['rd'] else None))
            else:
                known(cycle, p, 'commit0', 'commit1')
                for lane in ('0', '1'):
                    if p['commit'+lane]:
                        fields = ['tag', 'retire_pc', 'retire_insn', 'next_pc', 'rd', 'data']
                        known(cycle, p, *(k+lane for k in fields))
                        tag, pc, word, nxt, rd, data = (p[k+lane] for k in fields)
                        arch.append(events.commit(0, order+len(arch), str(tag), pc, word, nxt,
                                                  gpr=[rd, data] if rd else None))
        order += len(arch)
        yield events.frame(cycle, inputs=row['drive'], state=row['post'], arch=arch)


def reference(out, host, trace, config, seed, tool):
    import events
    from oracle import Machine, frames
    words = program(host)
    machine = Machine('rv32' if host == 'V0' else 'la32r', words, fx=True)
    header = events.header(design=host, image=digest(bytes().join(w.to_bytes(4, 'little') for w in words)),
                           seed=seed, config=config, model='Machine', tool=str(tool))
    ref, dut = out / 'expected.jsonl', out / 'actual.jsonl'
    events.write(ref, header, frames(machine, len(words)-int(host == 'P0')))
    observed = list(architecture(host, trace))
    events.write(dut, header, observed)
    result = events.compare(ref, dut, first=20, idle=60, prefix=out/'difference')
    check(result['ok'], 'architecture', result)
    return header, observed


def validate_cpu(host, trace, config):
    due = {}
    counts, stalls = [0, 0], [0, 0]
    products, dual, add1 = [], [], []
    stats = dict(raw=[], conflict=[], bypassed=[], wb=[], wake=[], redirect=[])
    live = {}
    for row in trace[1:]:
        cycle, d, p, post = (row[k] for k in ('cycle', 'drive', 'pre', 'post'))
        for key in stats:
            if key in p:
                known(cycle, p, key)
                if p[key]:
                    stats[key].append(cycle)
        for i in (0, 1):
            valid, count = f'cmd_valid{i}', f'count{i}'
            known(cycle, p, valid, count)
            fire = p[valid] and d[f'cmd_ready{i}']
            if p[valid] and not fire:
                stalls[i] += 1
            if d[f'local_reset{i}']:
                counts[i] = 0
            else:
                counts[i] += int(fire)
            check(post[count] == counts[i], 'cfu-state', cycle, i, counts[i], post[count])
        if host == 'V0':
            known(cycle, p, 'take0', 'take1', 'mul_issue', 'mul_done')
            if d["flush"]:
                check(list(live.values()) == [36] and not p["cmd_valid0"], "wrong-path", cycle)
                live.clear()
            issue, tag = p['mul_issue'], p['tag0']
            done, completed = p['mul_done'], p['mul_tag']
            for i in (0, 1):
                if p[f'take{i}']:
                    check(d[f'v{i}'] and p['take0'], 'accept', cycle, i)
                    live[p[f'tag{i}']] = d[f'pc{i}']
            if p['take1']:
                dual.append(cycle)
                if d['pc1'] == 28:
                    add1.append(cycle)
            if p['retire']:
                check(live.pop(p['token'], None) == p['pc'], 'token', cycle)
        else:
            known(cycle, p, 'issue_mul', 'wb', 'wake', 'ready0', 'ready1')
            issue, tag = p['issue_mul'], p['issue_tag']
            done, completed = p['wb'] and (p['wb_tag'] in due or (issue and tag == p['wb_tag'])), p['wb_tag']
            if p['wb'] and done:
                check(p['wake'], 'missing-wake', cycle, completed)
            if p['commit1']:
                dual.append(cycle)
        if issue:
            check(tag not in due, 'duplicate-product', cycle, tag)
            due[tag] = cycle + config['LATENCY']
        if done:
            check(due.pop(completed, None) == cycle, 'completion', cycle, completed)
            products.append(cycle)
        check(cycle not in due.values(), 'missing-completion', cycle)
    check(not live and not due and len(products) == 1, 'product-tail', live, due, products)
    check(counts == [0, 1] and stalls == [2, 0], 'counter-isolation', counts, stalls)
    if host == 'V0':
        check(dual and stats['conflict'], 'no-contention')
        check(bool(add1) == config.get('ADD1', True), 'lane-one', add1)
    else:
        check(len(stats['redirect']) == 1, 'redirect')
    if host == 'P0':
        stats.update(validate_ooo(trace, config))
    return dict(products=products, dual=dual, lane1=add1, stalls=stalls, cycles=len(trace), **stats)


def validate_ooo(trace, config):
    from oracle import Monitor
    monitor = Monitor(mul_latency=config['LATENCY'])
    live, completed = {}, {}
    squashed, high = [], []
    for row in trace[1:]:
        p, d, cycle = row['pre'], row['drive'], row['cycle']
        known(cycle, p, 'issue', 'empty')
        for i in ('0', '1'):
            if d['valid'+i] and p['ready'+i]:
                known(cycle, p, 'token'+i)
                token, pc = str(p['token'+i]), d['pc'+i]
                monitor.observe(cycle, 'accept', token, wake=pc != 36, write=True)
                live[token] = pc
                if i == '1' and pc == 28:
                    high.append(cycle)
        if p['wb']:
            known(cycle, p, 'wb_tag', 'wb_value')
            tag = str(p['wb_tag'])
            monitor.observe(cycle, 'complete', tag, data=p['wb_value'])
            monitor.observe(cycle, 'write', tag, data=p['wb_value'])
            check(p['wake'] == (live[tag] != 36), 'wake-target', cycle)
            if p['wake']:
                monitor.observe(cycle, 'wake', tag)
            completed[live[tag]] = cycle
        else:
            check(not p['wake'], 'spurious-wake', cycle)
        if p['issue']:
            known(cycle, p, 'issue_tag')
            tag = str(p['issue_tag'])
            pc = live[tag]
            check((pc == 8) == bool(p['issue_mul']), 'mul-decode', cycle)
            check(pc != 40, 'wrong-path-command', cycle)
            if pc == 16:
                check(8 in completed, 'issue-before-wake', cycle)
            monitor.observe(cycle, 'issue', tag, mul=pc == 8)
        for i in ('0', '1'):
            if p['commit'+i]:
                tag = str(p['tag'+i])
                monitor.observe(cycle, 'commit', tag)
                check(live.pop(tag) == p['retire_pc'+i], 'retire-link', cycle)
        if p['redirect']:
            for tag, pc in live.items():
                monitor.observe(cycle, 'kill', tag)
                squashed.append(pc)
            live.clear()
    monitor.finish()
    check(trace[-1]['post']['empty'] and 40 in squashed, 'recovery', squashed)
    if config['LATENCY'] == 3:
        check(completed[12] < completed[8], 'no-younger-completion', completed)
        check(bool(high) == config.get('ADD1', True), 'dispatch-one', high)
    return {'squashed': squashed, 'completion_by_pc': completed, 'high': high}
