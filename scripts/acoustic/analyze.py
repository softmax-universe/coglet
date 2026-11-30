#!/usr/bin/env python3
"""Summarise and gate M2b acoustic-proof runs (ADR-0044). Standard library only.

  analyze.py summarize <run-dir>...            distributions (JSON on stdout, table on stderr)
  analyze.py derive <run-dir>... [--out F]     thresholds from measured distributions (ADR rule)
  analyze.py check <thresholds.json> <run-dir> exit 0 only if every threshold holds
"""
import json
import math
import shlex
from collections import Counter
import sys
from pathlib import Path

# metric -> (kind-of-run, direction) ; 'max' metrics are latency-like upper bounds on |value|-style stats.
LATENCY = {
    'barge_to_acoustic_stop_ms': 'barge', 'play_to_acoustic_onset_ms': 'barge',
    'ptt_press_call_ms': 'barge', 'ptt_press_to_first_capture_ms': 'capture',
    'ptt_release_to_end_event_ms': 'capture', 'stimulus_scheduled_to_capture_ms': 'stimulus',
    'barge_to_acoustic_duck_ms': 'duck',
}


def load(dirs):
    runs, sessions = [], []
    for d in dirs:
        d = Path(d)
        sessions.append(json.loads((d / 'session.json').read_text()))
        runs += [json.loads(line) for line in (d / 'runs.jsonl').read_text().splitlines() if line.strip()]
    return runs, sessions


def session_inventory_failures(directory):
    """Validate a whole attempt, not just metric minima on the rows that survived.

    The harness writes `complete` only after all loops finish. The runner records
    requested counts before launch. Check exact trial identities as well as counts
    so duplicate or concatenated rows cannot replace missing trials. Historical v1
    predates duck; its CLI gate retains its original behavior.
    """
    d = Path(directory)
    try:
        if (d / 'log.txt').read_text().splitlines() != ['complete']:
            return ['session lacks an unambiguous successful completion marker']
        lines = [s[6:] for s in (d / 'env.txt').read_text().splitlines() if s.startswith('argv: ')]
        if len(lines) != 1:
            raise ValueError('missing or duplicate argv inventory')
        args = shlex.split(lines[0])
        allowed = {'--barge-runs', '--duck-runs', '--capture-runs', '--stimulus-runs',
                   '--ringdown-runs', '--offsets', '--seed', '--label', '--input-uid', '--output-uid', '--aec'}
        options = {}
        if len(args) % 2:
            raise ValueError('options must be explicit flag/value pairs')
        for flag, value in zip(args[::2], args[1::2]):
            if flag not in allowed or flag in options:
                raise ValueError(f'unknown or duplicate option {flag}')
            options[flag] = value
        counts = {kind: int(options[f'--{kind}-runs']) for kind in ('barge', 'duck', 'capture', 'stimulus')}
        counts['ringdown'] = int(options.get('--ringdown-runs', '0'))
        if any(not 0 <= n <= 10000 for n in counts.values()):
            raise ValueError('invalid trial count')
        session = json.loads((d / 'session.json').read_text())
        offsets = session['offsets_ms']
        requested_offsets = [int(s) for s in options.get('--offsets', '100,1000,1500,2100').split(',')]
        if (offsets != requested_offsets or not offsets or len(set(offsets)) != len(offsets)
                or any(type(x) is not int or x < 0 for x in offsets)):
            raise ValueError('invalid or mismatched offset inventory')
        if int(options['--seed']) != session['seed']:
            raise ValueError('seed differs from requested session')
        expected = Counter()
        for kind in ('barge', 'duck', 'capture', 'stimulus'):
            n = counts[kind] * (len(offsets) if kind == 'barge' else 1)
            expected.update((kind, i, None) for i in range(n))
        expected.update(('ringdown', i, f) for i in range(counts['ringdown'])
                        for f in (1000, 1400, 1800, 2200, 2600))
        rows = [json.loads(s) for s in (d / 'runs.jsonl').read_text().splitlines() if s.strip()]
        actual = Counter()
        for row in rows:
            if type(row.get('index')) is not int:
                raise ValueError('missing or invalid trial index')
            actual[(row['kind'], row['index'], row.get('frequency_hz'))] += 1
        if actual != expected:
            return [f'session trial inventory differs: missing={sum((expected-actual).values())}, '
                    f'unexpected/duplicate={sum((actual-expected).values())}']
        return []
    except (OSError, ValueError, KeyError, TypeError) as e:
        return [f'invalid session inventory: {e}']


def route_setter_recoveries(runs, sessions):
    """Count verified-route CoreAudio setter acceptances recorded by the harness."""
    return (sum(len(r.get('route_setter_recoveries', [])) for r in runs)
            + sum(len(x.get('calibration_route_setter_recoveries', [])) for x in sessions))


def pct(values, p):
    s = sorted(values)
    if not s:
        return None
    k = (len(s) - 1) * p
    lo, hi = math.floor(k), math.ceil(k)
    return s[lo] + (s[hi] - s[lo]) * (k - lo)


def dist(values):
    if not values:
        return {'n': 0}
    return {'n': len(values), 'min': round(min(values), 2), 'p50': round(pct(values, .5), 2),
            'p95': round(pct(values, .95), 2), 'p99': round(pct(values, .99), 2), 'max': round(max(values), 2),
            'mean': round(sum(values) / len(values), 2)}


def values(runs, metric, kind=None):
    return [r[metric] for r in runs if metric in r and type(r[metric]) in (int, float) and math.isfinite(r[metric])
            and (kind is None or r.get('kind') == kind)]


def summarize(runs):
    noisy = sum(1 for r in runs if r.get('noise_ok') is False)
    runs = [r for r in runs if r.get('noise_ok') is not False]  # lead-in already above the tone threshold
    out = {'noisy_runs_excluded': noisy, 'latency_ms': {m: dist(values(runs, m, k)) for m, k in LATENCY.items()}}
    barge = [r for r in runs if r.get('kind') == 'barge']
    out['heard_truncation'] = {
        'played_minus_acoustic_ms': dist(values(barge, 'played_minus_acoustic_ms')),
        'abs_error_ms': dist([abs(v) for v in values(barge, 'played_minus_acoustic_ms')]),
        'word_exact_rate': rate([r for r in barge if 'word_exact' in r], 'word_exact'),
        'over_credited_runs': sum(1 for r in barge if r.get('over_credited_words', 0) > 0),
        'runs_with_heard_measure': sum(1 for r in barge if 'word_exact' in r),
    }
    out['conformance'] = {k: {'runs': sum(1 for r in runs if r.get('kind') == k),
                              'conformant': sum(1 for r in runs if r.get('kind') == k and r.get('conformant'))}
                          for k in ('barge', 'capture', 'duck')}
    ducks = [r for r in runs if r.get('kind') == 'duck']
    out['duck'] = {
        'level_ratio': dist(values(ducks, 'duck_level_ratio')),
        'late_level_ratio': dist(values(ducks, 'duck_late_level_ratio')),
        'level_snr_db': dist(values(ducks, 'duck_level_snr_db')),
        'late_snr_db': dist(values(ducks, 'duck_late_snr_db')),
        'render_continued': sum(r.get('duck_render_continued') is True for r in ducks),
        'tone_missing': sum(r.get('tone_present_at_barge') is not True for r in ducks),
    }
    out['stimulus_missed'] = sum(1 for r in runs if r.get('stimulus_missed'))
    out['tone_missing_at_barge'] = sum(1 for r in barge if r.get('tone_present_at_barge') is False)
    direct = [r for r in runs if r.get('kind') == 'ringdown']
    out['direct_flush_diagnostic'] = {
        str(f): dist(values([r for r in direct if r.get('frequency_hz') == f], 'flush_to_acoustic_stop_ms'))
        for f in sorted({r['frequency_hz'] for r in direct})
    }
    rows = gap_control(runs)
    out['gap_control'] = {'n': len(rows), 'natural_fall_ms': dist([x['natural_fall_ms'] for x in rows]),
                          'separation_ms': dist([x['separation_ms'] for x in rows])}
    return out


WORD_PERIOD_MS = 600  # 5 words of 500 ms tone + 100 ms gap (spec/fixtures/speech timelines)
GAP_CONTROL_FRAC = 0.25  # the stop detector's own definition: 25% of the word's level


def natural_fall_by_word(runs):
    """Negative control for the stop detector, from recorded over-talk-duck envelopes.

    A duck never stops playback, so its envelope shows what 'first fall below 25% of the word level'
    reads when nothing is stopped: the word's own end plus room ring-down. Returns, for words 1-4
    (word 0 is partly pre-duck), the median fall time after that word's start. Scale-free, so the
    duck gain does not matter."""
    falls = {k: [] for k in range(1, 5)}
    for r in runs:
        env, on = r.get('envelope_norm'), r.get('play_to_acoustic_onset_ms')
        if r.get('kind') != 'duck' or not env or not isinstance(on, (int, float)):
            continue
        for k in falls:
            ws = on + WORD_PERIOD_MS * k
            level = [v for t, v in env if ws + 100 <= t <= ws + 450]
            if not level:
                continue
            ref, low, hit, first = sorted(level)[len(level) // 2], 0, None, 0
            for t, v in env:
                if t >= ws + 250:
                    low = low + 1 if v < GAP_CONTROL_FRAC * ref else 0
                    if low == 1:
                        first = t
                    if low >= 2:
                        hit = first - ws
                        break
            if hit is not None:
                falls[k].append(hit)
    return {k: pct(v, .5) for k, v in falls.items() if v}


def gap_control(runs):
    """For each barge run inside words 1-4: the stop a non-stopping adapter would show (natural fall,
    from the same detector) and its separation from the measured stop."""
    natural = natural_fall_by_word(runs)
    rows = []
    for r in runs:
        if r.get('kind') != 'barge' or r.get('noise_ok') is False:
            continue
        on, off, stop = r.get('play_to_acoustic_onset_ms'), r.get('offset_ms'), r.get('barge_to_acoustic_stop_ms')
        if not all(isinstance(x, (int, float)) for x in (on, off, stop)):
            continue
        k = int((off - on) // WORD_PERIOD_MS)
        if k not in natural:
            continue
        nat = natural[k] - (off - on - WORD_PERIOD_MS * k)
        rows.append({'natural_fall_ms': nat, 'separation_ms': nat - stop})
    return rows


def rate(runs, key):
    return round(sum(1 for r in runs if r.get(key)) / len(runs), 4) if runs else None


def ceil5(x):
    return int(math.ceil(x / 5.0) * 5)


def completeness_failures(runs):
    """Require fields on every supplied row; the CLI also validates whole-session inventory."""
    fails = []
    if any(r.get('noise_ok') is False for r in runs):
        fails.append('noisy runs invalidate the attempt; retain and repeat the whole attempt')
    for metric, kind in LATENCY.items():
        selected = [r for r in runs if r.get('kind') == kind]
        measured = values(selected, metric)
        if len(measured) != len(selected) or any(v < 0 for v in measured):
            fails.append(f'every {kind} run must have finite nonnegative {metric}')
    barge = [r for r in runs if r.get('kind') == 'barge']
    if any(r.get('tone_present_at_barge') is not True for r in barge):
        fails.append('every barge run must have audible tone at barge')
    if len(values(barge, 'played_minus_acoustic_ms')) != len(barge):
        fails.append('every barge run must have finite heard error')
    if any(type(r.get('word_exact')) is not bool or type(r.get('over_credited_words')) is not int
           for r in barge):
        fails.append('every barge run must have heard word and over-credit measurements')
    direct = [r for r in runs if r.get('kind') == 'ringdown']
    if len(values(direct, 'flush_to_acoustic_stop_ms')) != len(direct):
        fails.append('every direct-flush diagnostic must have a measured acoustic stop')
    snrs = values(direct, 'snr_db')
    if len(snrs) != len(direct) or any(v < 12 for v in snrs):
        fails.append('every direct-flush diagnostic must have at least 12 dB tone SNR')
    return fails


def derive(runs):
    """ADR-0044 rule: for each gated latency, p95 limit = ceil5(2*p95) and max limit = ceil5(2*max)
    (never below p99+20 ms); heard-truncation |error| likewise; counts/rates gated at observed
    worst case (over-crediting 0 of N, conformance 100%) only if that is what was observed."""
    errors = completeness_failures(runs)
    if errors:
        raise ValueError('; '.join(errors))
    s = summarize(runs)
    if s['duck']['level_ratio']['n'] < 5:
        raise ValueError('derive requires at least five measured over-talk-duck runs')
    if any(d['n'] < 5 for d in s['latency_ms'].values()):
        raise ValueError('derive requires at least five samples of every latency metric')
    t = {'version': 2, 'rule': 'p95_limit=ceil5(2*p95); max_limit=ceil5(max(2*max, p99+20)); sample counts are minimums',
         'latency_ms': {}, 'heard_truncation': {}}
    t['duck'] = {'min_n': max(5, s['duck']['level_ratio']['n'] // 4),
                 'level_ratio_min': 0.10, 'level_ratio_max': 0.45, 'snr_db_min': 12}
    for m, d in s['latency_ms'].items():
        if d['n'] >= 5:
            t['latency_ms'][m] = {'p95_max': ceil5(2 * d['p95']), 'max_max': ceil5(max(2 * d['max'], d['p99'] + 20)),
                                  'min_n': max(5, d['n'] // 4)}
    h = s['heard_truncation']
    if h['abs_error_ms'].get('n', 0) >= 5:
        a = h['abs_error_ms']
        t['heard_truncation']['abs_error_ms'] = {'p95_max': ceil5(2 * a['p95']), 'max_max': ceil5(max(2 * a['max'], a['p99'] + 20)),
                                                  'min_n': max(5, a['n'] // 4)}
        t['heard_truncation']['over_credited_runs_max'] = h['over_credited_runs'] if h['over_credited_runs'] else 0
        t['heard_truncation']['word_exact_rate_min'] = math.floor(max(0.0, (h['word_exact_rate'] or 0) - 0.1) * 20) / 20
    t['conformance_rate_min'] = 1.0
    t['stimulus_missed_max'] = 0
    # Version 3: the stop gate must also discriminate a non-stopping adapter (negative control).
    g = s['gap_control']
    if g['n'] < 20:
        raise ValueError('derive requires at least 20 barge runs with a gap negative control (duck envelopes)')
    floor = g['natural_fall_ms']['min']
    cap_p95, cap_max = int((floor - 45) // 5 * 5), int((floor - 30) // 5 * 5)
    stop = t['latency_ms']['barge_to_acoustic_stop_ms']
    stop['p95_max'], stop['max_max'] = min(stop['p95_max'], cap_p95), min(stop['max_max'], cap_max)
    t['version'] = 3
    # Late word level is normalised to the calibrated tone p10 (2 * detection threshold),
    # so an UNDUCKED word reads >= ~1.0;
    # 0.70 separates it from the 0.25-gain duck with room for the observed 0.29-0.47 spread.
    t['duck']['late_level_ratio_max'] = 0.70
    t['rule'] += ('; barge stop p95 limit <= floor5(natural_fall_min-45), max limit <= floor5(natural_fall_min-30), '
                  'where natural_fall is the same detector on an unstopped (duck) envelope')
    t['gap_control'] = {'min_n': max(20, g['n'] // 4), 'min_separation_ms': 60, 'margin_ms': 30,
                        'natural_fall_floor_ms': round(floor, 1)}
    return t


def check(thresholds, runs):
    s = summarize(runs)
    fails, notes = [], []
    if thresholds.get('version', 1) >= 3:
        lim, g = thresholds.get('gap_control'), s['gap_control']
        if not lim:
            fails.append('version-3 thresholds must gate the gap negative control')
        elif g['n'] < lim['min_n']:
            fails.append(f'gap control: only {g["n"]} runs (< {lim["min_n"]})')
        else:
            ok = g['separation_ms']['min'] >= lim['min_separation_ms']
            (notes if ok else fails).append(
                f'gap control: stop is {g["separation_ms"]["min"]} ms faster than a non-stopping adapter at worst '
                f'({"ok" if ok else "need"} >= {lim["min_separation_ms"]})')
            stop_max = thresholds['latency_ms'].get('barge_to_acoustic_stop_ms', {}).get('max_max', math.inf)
            # Frozen at derivation: the gate itself must sit a margin below the pooled natural-fall floor.
            cap = lim['natural_fall_floor_ms'] - lim['margin_ms']
            if stop_max > cap:
                fails.append(f'barge stop max limit {stop_max} ms is within {lim["margin_ms"]} ms of the frozen '
                             f'non-stopping floor {lim["natural_fall_floor_ms"]} ms')
            # This session: a non-stopping adapter must still fail the gate here.
            if stop_max >= g['natural_fall_ms']['min']:
                fails.append(f'barge stop max limit {stop_max} ms would pass a non-stopping adapter (this session '
                             f'natural fall floor {g["natural_fall_ms"]["min"]} ms)')
    if thresholds.get('version', 1) >= 2:
        fails.extend(completeness_failures(runs))
        if 'duck' not in thresholds or set(thresholds['latency_ms']) != set(LATENCY):
            fails.append('version-2 thresholds must gate duck and every latency metric')
        if 'abs_error_ms' not in thresholds.get('heard_truncation', {}):
            fails.append('version-2 thresholds must gate heard error')
    for m, lim in thresholds['latency_ms'].items():
        d = s['latency_ms'].get(m, {'n': 0})
        if d['n'] < lim['min_n']:
            fails.append(f'{m}: only {d["n"]} samples (< {lim["min_n"]})'); continue
        for stat, key in (('p95', 'p95_max'), ('max', 'max_max')):
            ok = d[stat] <= lim[key]
            (notes if ok else fails).append(f'{m} {stat}={d[stat]} {"<=" if ok else ">"} {lim[key]}')
    ht = thresholds.get('heard_truncation', {})
    h = s['heard_truncation']
    if 'abs_error_ms' in ht:
        a, lim = h['abs_error_ms'], ht['abs_error_ms']
        if a.get('n', 0) < lim['min_n']:
            fails.append(f'heard abs_error: only {a.get("n", 0)} samples')
        else:
            for stat, key in (('p95', 'p95_max'), ('max', 'max_max')):
                ok = a[stat] <= lim[key]
                (notes if ok else fails).append(f'heard |played-acoustic| {stat}={a[stat]} {"<=" if ok else ">"} {lim[key]}')
        ok = h['over_credited_runs'] <= ht['over_credited_runs_max']
        (notes if ok else fails).append(f'over_credited_runs={h["over_credited_runs"]} max {ht["over_credited_runs_max"]}')
        ok = (h['word_exact_rate'] or 0) >= ht['word_exact_rate_min']
        (notes if ok else fails).append(f'word_exact_rate={h["word_exact_rate"]} min {ht["word_exact_rate_min"]}')
    for k, c in s['conformance'].items():
        if k == 'duck' and 'duck' not in thresholds:
            continue  # Historical version-1 sessions predate duck qualification.
        ok = c['runs'] > 0 and c['conformant'] / c['runs'] >= thresholds['conformance_rate_min']
        (notes if ok else fails).append(f'conformance {k}: {c["conformant"]}/{c["runs"]}')
    ok = s['stimulus_missed'] <= thresholds['stimulus_missed_max']
    (notes if ok else fails).append(f'stimulus_missed={s["stimulus_missed"]}')
    if 'duck' in thresholds:
        lim, d = thresholds['duck'], s['duck']
        ratios = d['level_ratio']
        if ratios['n'] < lim['min_n']:
            fails.append(f'duck level: only {ratios["n"]} samples')
        elif not (lim['level_ratio_min'] <= ratios['min'] <= ratios['max'] <= lim['level_ratio_max']):
            fails.append(f'duck level ratio out of range: {ratios}')
        if d['render_continued'] != s['conformance']['duck']['runs'] or d['tone_missing']:
            fails.append('duck must have pre-barge tone and continued rendered playback in every run')
        n = s['conformance']['duck']['runs']
        if ratios['n'] != n or s['latency_ms']['barge_to_acoustic_duck_ms']['n'] != n:
            fails.append('every accepted duck run must have finite latency and level measurements')
        for name in ('late_level_ratio', 'level_snr_db', 'late_snr_db'):
            metric = d[name]
            if metric['n'] != n or n == 0:
                fails.append(f'every duck run must have {name}')
            elif name == 'late_level_ratio':
                top = lim.get('late_level_ratio_max', lim['level_ratio_max'])
                if not (lim['level_ratio_min'] <= metric['min'] <= metric['max'] <= top):
                    fails.append('duck late level ratio out of range')
            elif metric['min'] < lim['snr_db_min']:
                fails.append(f'duck {name} below required SNR')
    return fails, notes


def main(argv):
    if len(argv) < 3:
        print(__doc__); return 2
    cmd = argv[1]
    if cmd == 'check':
        thresholds = json.loads(Path(argv[2]).read_text())
        if thresholds.get('version', 1) >= 2:
            failures = session_inventory_failures(argv[3])
            if failures:
                for failure in failures: print('FAIL', failure)
                return 1
        runs, sessions = load([argv[3]])
        if not all(x.get('acoustic_coupling_ok') for x in sessions):
            print('FAIL: speaker->microphone coupling check failed in session'); return 1
        fails, notes = check(thresholds, runs)
        for n in notes: print('ok  ', n)
        # Informational, not gated: verified-route setter acceptances (see abort-diagnosis.md).
        accepted = route_setter_recoveries(runs, sessions)
        print(f'info route_setter_recoveries={accepted}')
        for f in fails: print('FAIL', f)
        print('PASS' if not fails else 'FAIL'); return 1 if fails else 0
    out = None
    dirs = []
    a = argv[2:]
    while a:
        x = a.pop(0)
        if x == '--out': out = a.pop(0)
        else: dirs.append(x)
    if cmd == 'derive':
        failures = [f'{d}: {f}' for d in dirs for f in session_inventory_failures(d)]
        if failures:
            for failure in failures: print('FAIL', failure)
            return 1
    runs, sessions = load(dirs)
    result = derive(runs) if cmd == 'derive' else summarize(runs)
    text = json.dumps(result, indent=2, sort_keys=True)
    if out: Path(out).write_text(text + '\n')
    print(text); return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv))
