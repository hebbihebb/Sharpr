#!/usr/bin/env python3
"""Performance baselines for Sharpr (Work Order item 41, D56).

Drives a release build through a fixed browse-and-search session, off screen,
on a copy of the user's library data, and summarizes the bench logs.

    python3 tools/baseline.py                       # build, run, report
    python3 tools/baseline.py --binary old=PATH --binary new=PATH
                                                    # paired, interleaved runs
    python3 tools/baseline.py --compare A.json B.json

Everything is written below --out (default .tmp/baselines, gitignored). The
live data, cache and settings are only read. The pictures themselves are only
read: the session browses and searches, nothing else. See
docs/reference/development.md, "Performance Baselines".
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import sqlite3
import statistics
import subprocess
import sys
import time

REPO = Path(__file__).resolve().parent.parent
CRATE = REPO / 'sharpr'
HOME = Path.home()
SCHEMA_PATH = 'io/github/hebbihebb/Sharpr'
IMAGE_TYPES = {'jpg', 'jpeg', 'jxl', 'png', 'gif', 'webp', 'tiff', 'tif', 'bmp', 'ico',
               'avif', 'heic', 'heif'}
# As in bench_script.rs.
BLANK_AFTER_MS = 3000
VARIANTS = ('warm-idle', 'cold-idle', 'warm-active', 'cold-active')
# The laptop has 15 GB and a desktop in use: a 9 GB cap once let the machine
# run out of memory (December 7, 2026).
MEMORY_SCOPE = ['systemd-run', '--user', '--scope', '--quiet',
                '-p', 'MemoryMax=6G', '-p', 'MemorySwapMax=0']
MEMORY_NEEDED_MB = 6000
VISUAL_QUERIES = ['mountain lake at sunset', 'city street at night with neon lights',
                  'foggy forest in the morning', 'portrait painting of a woman']
CHIP_QUERIES = [('chips-resolution', '4k png ', True), ('chips-aspect', '16:9 jpg ', True),
                ('chips-detail', '4k upscaled ', True)]


# ---------------------------------------------------------------------------
# Preparation: fixtures, folder choice, template copy of the library data
# ---------------------------------------------------------------------------

def images_in(folder):
    return sorted(p for p in folder.iterdir()
                  if p.is_file() and not p.is_symlink()
                  and p.suffix.lower().lstrip('.') in IMAGE_TYPES)


def folders_by_size(root):
    found = []
    for directory, names, _ in os.walk(root):
        names[:] = [n for n in names if not n.startswith('.')]
        count = len(images_in(Path(directory)))
        if count:
            found.append((count, directory))
    return sorted(found, key=lambda item: (-item[0], item[1]))


def reflink(source, target):
    subprocess.run(['cp', '--reflink=auto', '--preserve=timestamps', '--', str(source),
                    str(target)], check=True)


def reflink_tree(source, target):
    subprocess.run(['cp', '-a', '--reflink=auto', '--', str(source), str(target)], check=True)


def build_fixtures(fixtures, library_folders):
    """Frozen folders of copies (reflinks), so counts never drift between runs."""
    pool = []
    for _, folder in library_folders:
        pool.extend(images_in(Path(folder)))
    by_type = {}
    for path in pool:
        kind = path.suffix.lower().lstrip('.')
        by_type.setdefault('jpg' if kind == 'jpeg' else kind, []).append(path)

    def spread(items, count):
        step = max(1, len(items) // count) if items else 1
        return items[::step][:count]

    def fill(name, sources):
        folder = fixtures / name
        folder.mkdir(parents=True)
        for number, source in enumerate(sources):
            reflink(source, folder / f'{number:05d}{source.suffix.lower()}')
        return folder

    small = spread(by_type.get('jpg', []), 30) + spread(by_type.get('png', []), 10)
    fill('small', small)
    large = (pool * (2400 // max(1, len(pool)) + 1))[:2400]
    fill('large', large)
    mixed_sources = []
    for kind, count in (('jpg', 80), ('png', 40), ('webp', 40), ('jxl', 40)):
        mixed_sources += spread(by_type.get(kind, []), count)
    mixed = fill('mixed', mixed_sources)
    # Formats the library has few or none of are converted from its JPEGs.
    # No HEIC: no tool here writes it.
    for number, source in enumerate(spread(by_type.get('jpg', [])[3:], 40)):
        kind = ('gif', 'bmp', 'tiff', 'avif')[number % 4]
        target = mixed / f'x{number:03d}.{kind}'
        if kind == 'avif':
            command = ['ffmpeg', '-loglevel', 'error', '-i', str(source), '-vf',
                       'scale=trunc(iw/2)*2:trunc(ih/2)*2,format=yuv420p', '-c:v', 'libsvtav1',
                       '-frames:v', '1', str(target)]
        else:
            command = ['magick', f'{source}[0]', str(target)]
        if not shutil.which(command[0]) or subprocess.run(
                command, env=dict(os.environ, SVT_LOG='1')).returncode != 0:
            print(f'  note: could not make {target.name}')


def read_gsettings():
    dump = subprocess.run(['dconf', 'dump', f'/{SCHEMA_PATH}/'], check=True,
                          capture_output=True, text=True).stdout
    values = {}
    for line in dump.splitlines():
        if '=' in line and not line.startswith('['):
            key, value = line.split('=', 1)
            values[key] = value
    return values


def unquote(value):
    """A GVariant string literal as dconf prints it."""
    body = value[1:-1]
    out, escaped = [], False
    for char in body:
        if escaped or char != '\\':
            out.append(char)
            escaped = False
        else:
            escaped = True
    return ''.join(out)


def quote(text):
    return "'" + text.replace('\\', '\\\\').replace("'", "\\'") + "'"


def active_library(values):
    libraries = json.loads(unquote(values.get('libraries-json', "'[]'")))
    wanted = unquote(values.get('active-library-id', "''"))
    chosen = next((l for l in libraries if l['id'] == wanted), libraries[0] if libraries else None)
    if chosen is None:
        chosen = {'id': 'baseline', 'name': 'Pictures', 'root': str(HOME / 'Pictures'),
                  'folder_mode': 'drill_down', 'ignored_folders': []}
    roots = [chosen['root'], *chosen.get('extra_roots', [])]
    network = str(HOME / 'Network')
    if any(root == network or root.startswith(network + '/') for root in roots):
        raise SystemExit('The active library has a network root; refusing to walk it.')
    return chosen


def keyfile_text(values, library, start_folder):
    """The real settings, reduced to the active library and a fixed start."""
    library = dict(library, last_folder=start_folder)
    values = dict(values)
    values['libraries-json'] = quote(json.dumps([library]))
    values['active-library-id'] = quote(library['id'])
    values['last-folder'] = quote(start_folder)
    values['library-root'] = quote('')
    values['window-width'] = '1920'
    values['window-height'] = '1080'
    lines = [f'[{SCHEMA_PATH}]'] + [f'{k}={v}' for k, v in sorted(values.items())]
    return '\n'.join(lines) + '\n'


def copy_database(source, target):
    for suffix in ('', '-wal', '-shm'):
        Path(f'{target}{suffix}').unlink(missing_ok=True)
    live = sqlite3.connect(f'file:{source}?mode=ro', uri=True)
    copy = sqlite3.connect(target)
    with copy:
        live.backup(copy)
    copy.close()
    live.close()


def copy_live_state(template):
    data, cache, config = (template / n for n in ('data', 'cache', 'config'))
    for directory in (data, cache, config):
        directory.mkdir(parents=True)
    live_data = HOME / '.local/share/sharpr'
    if live_data.is_dir():
        reflink_tree(live_data, data / 'sharpr')
        for source in live_data.iterdir():
            if source.suffix in ('.sqlite', '.sqlite3'):
                copy_database(source, data / 'sharpr' / source.name)
    for name in ('sharpr-models', 'icons', 'fonts'):
        if (HOME / '.local/share' / name).exists():
            (data / name).symlink_to(HOME / '.local/share' / name)
    live_cache = HOME / '.cache'
    if (live_cache / 'sharpr').is_dir():
        reflink_tree(live_cache / 'sharpr', cache / 'sharpr')
        shutil.rmtree(cache / 'sharpr' / 'logs', ignore_errors=True)
    # The desktop's own thumbnails, which Sharpr reads first.
    if (live_cache / 'thumbnails').is_dir():
        reflink_tree(live_cache / 'thumbnails', cache / 'thumbnails')
    if (HOME / '.config/sharpr').is_dir():
        reflink_tree(HOME / '.config/sharpr', config / 'sharpr')
    if (HOME / '.config/user-dirs.dirs').is_file():
        reflink(HOME / '.config/user-dirs.dirs', config / 'user-dirs.dirs')


def prepare(out, reprepare):
    plan_path = out / 'plan.json'
    if plan_path.is_file() and not reprepare:
        return json.loads(plan_path.read_text())
    for name in ('fixtures', 'template', 'runs'):
        shutil.rmtree(out / name, ignore_errors=True)
    out.mkdir(parents=True, exist_ok=True)
    values = read_gsettings()
    library = active_library(values)
    folders = folders_by_size(library['root'])
    ignored = library.get('ignored_folders', [])
    folders = [f for f in folders if not any(Path(f[1]).is_relative_to(i) for i in ignored)]
    if len(folders) < 10:
        raise SystemExit('The session needs a library with at least ten image folders.')
    print('Building fixture folders (reflink copies)...')
    build_fixtures(out / 'fixtures', folders)
    print('Copying library data, cache and settings...')
    copy_live_state(out / 'template')
    plan = {
        'prepared': time.strftime('%Y-%m-%d %H:%M'),
        'library': library,
        'gsettings': values,
        'start': folders[0],
        # Real folders for rapid switching; the last of each burst is new.
        'switch': folders[1:10],
        'fixtures': {name: [len(images_in(out / 'fixtures' / name)),
                            str(out / 'fixtures' / name)]
                     for name in ('small', 'mixed', 'large')},
    }
    plan_path.write_text(json.dumps(plan, indent=1))
    return plan


# ---------------------------------------------------------------------------
# The scripted session
# ---------------------------------------------------------------------------

def session(plan, variant):
    fixtures = {name: folder for name, (_, folder) in plan['fixtures'].items()}
    switch = [folder for _, folder in plan['switch']]
    # A fixed, scattered set of places (golden-ratio sequence).
    fractions = [round((0.05 + i * 0.6180339887) % 1.0, 4) for i in range(24)]
    steps = [
        {'do': 'startup'},
        {'do': 'wait_indexing', 'state': variant.split('-')[1], 'timeout_s': 600},
        {'do': 'pause', 'ms': 2000},
        {'do': 'open', 'label': 'small', 'folder': fixtures['small'], 'settle_ms': 2000},
        {'do': 'open', 'label': 'mixed', 'folder': fixtures['mixed'], 'settle_ms': 2000},
        # No rest: the scrolling that follows overlaps the folder's loading.
        {'do': 'open', 'label': 'large', 'folder': fixtures['large'], 'settle_ms': 0},
        {'do': 'jumps', 'label': 'jumps', 'fractions': fractions},
        {'do': 'fling', 'label': 'fling', 'pixels_per_tick': 330.0, 'ticks': 120, 'tick_ms': 16},
        # Rapid switching: three bursts, each ending on a folder not yet seen.
        {'do': 'switch', 'label': 'switch1', 'interval_ms': 150,
         'folders': [switch[0], switch[1], fixtures['small'], switch[2]]},
        {'do': 'switch', 'label': 'switch2', 'interval_ms': 80,
         'folders': [switch[3], switch[0], fixtures['mixed'], switch[4], switch[1], switch[5]]},
        {'do': 'switch', 'label': 'switch3', 'interval_ms': 40,
         'folders': [switch[2], switch[3], fixtures['large'], switch[4], switch[6]]},
        {'do': 'open', 'label': 'mixed-again', 'folder': fixtures['mixed'], 'settle_ms': 2000},
        {'do': 'step', 'label': 'mixed', 'count': 60, 'pause_ms': 120},
        {'do': 'burst', 'label': 'mixed', 'count': 25, 'interval_ms': 33},
        {'do': 'open', 'label': 'library', 'folder': plan['start'][1],
         'settle_ms': 2000},
        {'do': 'step', 'label': 'library', 'count': 60, 'pause_ms': 120},
    ]
    for number, query in enumerate(VISUAL_QUERIES):
        steps.append({'do': 'search', 'label': f'visual{number + 1}', 'query': query,
                      'whole_library': True})
    for label, query, whole in CHIP_QUERIES:
        # Twice: the first reads what the second finds cached.
        for suffix in ('', '-again'):
            steps.append({'do': 'search', 'label': label + suffix, 'query': query,
                          'whole_library': whole})
    return steps


def priming_session(plan):
    """Fills the template's thumbnail cache and index for every folder used."""
    steps = [{'do': 'startup'}, {'do': 'wait_indexing', 'state': 'idle', 'timeout_s': 3600}]
    folders = [(count, folder) for count, folder in plan['fixtures'].values()]
    for count, folder in folders + plan['switch'] + [plan['start']]:
        places = max(1, count // 4)
        steps.append({'do': 'open', 'label': 'prime', 'folder': folder, 'settle_ms': 500})
        steps.append({'do': 'jumps', 'label': 'prime',
                      'fractions': [i / places for i in range(min(places + 1, 999))]})
        steps.append({'do': 'pause', 'ms': 3000})
    steps.append({'do': 'wait_indexing', 'state': 'idle', 'timeout_s': 3600})
    return steps


# ---------------------------------------------------------------------------
# Running one session
# ---------------------------------------------------------------------------

def descendants(pid):
    children = {}
    for entry in Path('/proc').iterdir():
        if entry.name.isdigit():
            try:
                stat = (entry / 'stat').read_text()
            except OSError:
                continue
            parent = int(stat.rsplit(') ', 1)[1].split()[1])
            children.setdefault(parent, []).append(int(entry.name))
    queue, found = [pid], []
    while queue:
        for child in children.get(queue.pop(), []):
            found.append(child)
            queue.append(child)
    return found


def tree_rss_kb(root):
    """Sharpr plus its llama-server and glycin loader processes."""
    pids = descendants(root)
    app = None
    for pid in pids:
        try:
            if Path(f'/proc/{pid}/comm').read_text().strip() == 'sharpr':
                app = pid
        except OSError:
            pass
    if app is None:
        return 0
    total = 0
    for pid in [app, *descendants(app)]:
        try:
            for line in Path(f'/proc/{pid}/status').read_text().splitlines():
                if line.startswith('VmRSS:'):
                    total += int(line.split()[1])
        except OSError:
            pass
    return total


def available_mb():
    for line in Path('/proc/meminfo').read_text().splitlines():
        if line.startswith('MemAvailable:'):
            return int(line.split()[1]) // 1024
    return 0


def wait_for_memory():
    """Starts nothing heavy until enough memory is free."""
    waited = 0
    while available_mb() < MEMORY_NEEDED_MB:
        if waited == 0:
            print(f'waiting: {available_mb()} MB available, need {MEMORY_NEEDED_MB}', flush=True)
        if waited >= 3600:
            raise SystemExit('Not enough free memory for an hour; stopping.')
        time.sleep(10)
        waited += 10


def cgroup_memory(pid):
    """The run scope's peak, and how often it hit its cap or was OOM-killed."""
    try:
        group = Path(f'/proc/{pid}/cgroup').read_text().strip().split('::')[1]
        if not group.endswith('.scope'):
            return None
        base = Path('/sys/fs/cgroup') / group.lstrip('/')
        events = dict(line.split() for line in (base / 'memory.events').read_text().splitlines())
        return {'peak_mb': int((base / 'memory.peak').read_text()) // (1 << 20),
                'cap_hits': int(events['max']), 'oom_kills': int(events['oom_kill'])}
    except (OSError, IndexError, KeyError, ValueError):
        return None


def run_app(binary, schemas, state, steps, plan, run_dir, timeout):
    run_dir.mkdir(parents=True, exist_ok=True)
    script = run_dir / 'script.json'
    script.write_text(json.dumps(steps, indent=1))
    keyfile = state / 'config' / 'glib-2.0' / 'settings' / 'keyfile'
    keyfile.parent.mkdir(parents=True, exist_ok=True)
    keyfile.write_text(keyfile_text(plan['gsettings'], plan['library'], plan['start'][1]))
    log = run_dir / 'bench.jsonl'
    environment = {
        'GSETTINGS_BACKEND': 'keyfile',
        'GSETTINGS_SCHEMA_DIR': str(schemas),
        'XDG_DATA_HOME': str(state / 'data'),
        'XDG_CONFIG_HOME': str(state / 'config'),
        'XDG_CACHE_HOME': str(state / 'cache'),
        'SHARPR_BENCH': '1',
        'SHARPR_BENCH_LOG': str(log),
        'SHARPR_BENCH_LOG_LIMIT': '0',
        'SHARPR_BENCH_SCRIPT': str(script),
    }
    # The shell notes the time just before it becomes Sharpr, so startup
    # includes loading the program but not the private compositor.
    stamp = run_dir / 'exec-ms'
    command = [*MEMORY_SCOPE, sys.executable, str(REPO / 'tools/gtk-offscreen.py'), '--',
               'env', *[f'{k}={v}' for k, v in environment.items()],
               'sh', '-c', 'date +%s%3N > "$1"; exec "$2"', 'sh', str(stamp), str(binary)]
    peak, group = 0, None
    wait_for_memory()
    # Flush the copy just made: the keyfile settings are written with fsync on
    # the main thread, which would otherwise wait for it.
    os.sync()
    time.sleep(3)
    with (run_dir / 'output.log').open('w') as output:
        process = subprocess.Popen(command, stdout=output, stderr=subprocess.STDOUT,
                                   start_new_session=True)
        deadline = time.monotonic() + timeout
        while process.poll() is None:
            peak = max(peak, tree_rss_kb(process.pid))
            group = cgroup_memory(process.pid) or group
            if time.monotonic() > deadline:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait()
                raise SystemExit(f'{run_dir}: timed out after {timeout} s')
            time.sleep(0.25)
    events = load(log)
    if process.returncode != 0 or not any(e['event'] == 'script.done' for e in events):
        raise SystemExit(f'{run_dir}: the session did not finish (see output.log, bench.jsonl)')
    meta = {'exec_unix_ms': int(stamp.read_text()), 'peak_tree_rss_kb': peak,
            'memory_scope': group}
    (run_dir / 'meta.json').write_text(json.dumps(meta))
    return events, meta


def fresh_state(out, run_dir, variant):
    """A copy of the primed template for one run."""
    cache_kind, indexing = variant.split('-')
    state = run_dir / 'state'
    shutil.rmtree(state, ignore_errors=True)
    state.mkdir(parents=True)
    reflink_tree(out / 'template' / 'data', state / 'data')
    reflink_tree(out / 'template' / 'config', state / 'config')
    if cache_kind == 'warm':
        reflink_tree(out / 'template' / 'cache', state / 'cache')
    else:
        (state / 'cache').mkdir()
    if indexing == 'active':
        # Give the background services real work: half the search vectors
        # and every real-detail estimate are removed from this copy.
        for database, statement in (
                ('visual-search.sqlite', 'DELETE FROM vectors WHERE rowid % 2 = 0'),
                ('library-index.sqlite', 'DELETE FROM image_detail')):
            connection = sqlite3.connect(state / 'data' / 'sharpr' / database)
            with connection:
                connection.execute(statement)
            connection.close()
    return state


# ---------------------------------------------------------------------------
# Metrics
# ---------------------------------------------------------------------------

def load(path):
    events = []
    if path.is_file():
        for line in path.open():
            try:
                events.append(json.loads(line))
            except json.JSONDecodeError:
                pass
    return events


def quantile(values, fraction):
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(fraction * len(ordered)))]


def metrics(events, meta):
    result, problems, notes = {}, [], {}
    start = next(e for e in events if e['event'] == 'app.start')

    def named(name):
        return [e for e in events if e['event'] == name]

    ready = named('folder.open.ready')
    viewer = {e['fields']['id']: e for e in named('script.viewer')}
    visible = {e['fields']['id']: e for e in named('script.visible')}
    applies = {}
    for event in named('thumbnail.apply'):
        applies.setdefault(event['fields']['path'], []).append(event['ts_ms'])

    result['startup_exec_to_folder_ms'] = ready[0]['unix_ms'] - meta['exec_unix_ms']
    result['startup_folder_ms'] = ready[0]['ts_ms'] - start['ts_ms']

    latencies = {'scroll': [], 'folder_change': []}
    fills = []
    blank_rows = []
    for event in named('script.input'):
        f, t0 = event['fields'], event['ts_ms']
        ident, label, kind = f['id'], f['label'], f['kind']
        if kind == 'startup':
            t0 = start['ts_ms']
            if ident in viewer:
                result['startup_viewer_ms'] = viewer[ident]['ts_ms'] - t0
        if kind in ('open', 'switch'):
            folder = f['extra']['folder']
            done = next((e for e in ready if e['ts_ms'] >= event['ts_ms']
                         and e['fields']['path'] == folder), None)
            if done and label != 'prime':
                key = f'open_{label}' if kind == 'open' else label
                result[f'{key}_folder_ms'] = done['ts_ms'] - t0
                if ident in viewer:
                    result[f'{key}_viewer_ms'] = viewer[ident]['ts_ms'] - t0
        shown = visible.get(ident)
        if shown is None or label == 'prime':
            continue
        if not shown['fields']['ok'] and not shown['fields']['blank']:
            problems.append(f'{label}: no filmstrip rows appeared')
        filled = shown['ts_ms'] - t0
        blank = shown['fields']['blank']
        if blank:
            # `filled` then ends where the last row that did fill, filled.
            filled -= BLANK_AFTER_MS
            blank_rows.extend(f'{label}: {Path(r["path"]).name} '
                              f'({r["shown_px"]:.0f} of {r["height_px"]:.0f} px on screen)'
                              for r in blank)
        waits = []
        for path in shown['fields']['paths']:
            when = next((t for t in applies.get(path, []) if t0 <= t <= shown['ts_ms']), None)
            if when is not None:
                waits.append(when - t0)
        if kind == 'startup':
            result['startup_thumbnails_ms'] = filled
        elif kind == 'open':
            result[f'open_{label}_thumbnails_ms'] = filled
            latencies['folder_change'] += waits
        elif kind == 'switch':
            result[f'{label}_thumbnails_ms'] = filled
            latencies['folder_change'] += waits
        elif kind == 'jump':
            fills.append(filled)
            latencies['scroll'] += waits
        elif kind == 'fling':
            result['fling_stop_to_thumbnails_ms'] = filled

    result['blank_visible_rows'] = len(blank_rows)
    notes['blank_rows'] = blank_rows
    for name, values in latencies.items():
        notes[f'{name}_thumbnail_samples'] = len(values)
        if values:
            result[f'thumbnail_{name}_p50_ms'] = quantile(values, .5)
            result[f'thumbnail_{name}_p95_ms'] = quantile(values, .95)
    if fills:
        result['jump_fill_p50_ms'] = quantile(fills, .5)
        result['jump_fill_p95_ms'] = quantile(fills, .95)
    worker = [e['fields']['worker_ms'] for e in named('thumbnail.apply')]
    notes['thumbnails_applied'] = len(worker)
    if worker:
        result['thumbnail_worker_p50_ms'] = quantile(worker, .5)
        result['thumbnail_worker_p95_ms'] = quantile(worker, .95)

    steps, visual, searches = {}, [], {}
    for event in named('script.measure'):
        f = event['fields']
        if not f['ok']:
            problems.append(f'{f["label"]} {f["kind"]}: timed out')
        if f['kind'] == 'step':
            steps.setdefault(f['label'], []).append(f['ms'])
        elif f['kind'] == 'burst':
            result[f'viewer_burst_{f["label"]}_ms'] = round(f['ms'], 1)
        elif f['kind'] == 'search':
            searches[f['label']] = round(f['ms'], 1)
            notes[f'results_{f["label"]}'] = f['extra']['results']
            if f['label'].startswith('visual'):
                visual.append(round(f['ms'], 1))
    for label, values in steps.items():
        notes[f'viewer_{label}_samples'] = len(values)
        result[f'viewer_{label}_p50_ms'] = round(quantile(values, .5), 1)
        result[f'viewer_{label}_p95_ms'] = round(quantile(values, .95), 1)
    if visual:
        # The first query also starts the text-only model server.
        result['search_visual_first_ms'] = visual[0]
        if len(visual) > 1:
            result['search_visual_ms'] = round(statistics.median(visual[1:]), 1)
    for label, ms in searches.items():
        if not label.startswith('visual'):
            result[f'search_{label.replace("-", "_")}_ms'] = ms

    first_ready = ready[0]['ts_ms']
    for name, keep in (('startup', lambda t: t < first_ready),
                       ('session', lambda t: t >= first_ready)):
        late = [e['fields']['late_ms'] for e in named('mainloop.stall') if keep(e['ts_ms'])]
        result[f'stalls_{name}_count'] = len(late)
        result[f'stalls_{name}_worst_ms'] = max(late, default=0)

    notes['memory_scope'] = meta.get('memory_scope')
    done = named('script.done')[-1]['fields']
    result['peak_rss_mb'] = round(done['peak_rss_kb'] / 1024)
    result['peak_rss_with_children_mb'] = round(meta['peak_tree_rss_kb'] / 1024)
    notes['indexing_at_start'] = [e['fields'] for e in named('script.indexing')]
    notes['indexing_at_end'] = done['indexing']
    for event in named('script.indexing'):
        if not event['fields']['reached']:
            problems.append(f'indexing never became {event["fields"]["wanted"]}')
    return result, problems, notes


# ---------------------------------------------------------------------------
# Aggregation, limits and comparison
# ---------------------------------------------------------------------------

def floor_for(name):
    """The smallest change worth calling a regression, per kind of metric."""
    if name == 'blank_visible_rows' or name.startswith('stalls') and name.endswith('count'):
        return 1
    if name.startswith('stalls'):
        return 25
    if name.endswith('_mb'):
        return 25
    return 16  # one frame


def limit(name, summary):
    allowance = max(0.05 * summary['median'], 2 * summary['spread'], floor_for(name))
    return round(summary['median'] + allowance, 1)


def spread(values):
    """Maximum minus minimum; from five runs, without the one furthest from
    the median, so a single stray run does not set the limit."""
    if len(values) >= 5:
        middle = statistics.median(values)
        values = sorted(values, key=lambda v: abs(v - middle))[:-1]
    return round(max(values) - min(values), 1)


def summarize(runs):
    names = sorted({k for run in runs for k in run})
    table = {}
    for name in names:
        values = [run[name] for run in runs if name in run]
        table[name] = {'median': round(statistics.median(values), 1),
                       'min': min(values), 'max': max(values),
                       'spread': spread(values), 'n': len(values)}
        table[name]['limit'] = limit(name, table[name])
    return table


def pool(directories, out):
    """One report from the runs of several batches of the same plan."""
    collected, problems, scopes = {}, {}, []
    for directory in directories:
        for path in sorted(directory.glob('*/metrics.json')):
            label, cache, indexing, rep = path.parent.name.rsplit('-', 3)
            data = json.loads(path.read_text())
            key = (label, f'{cache}-{indexing}')
            collected.setdefault(key, []).append(data['metrics'])
            problems.setdefault(key, []).extend(
                f'{directory.name} run {rep}: {p}' for p in data['problems'])
            if data['notes'].get('memory_scope'):
                scopes.append(data['notes']['memory_scope'])
    if not collected:
        raise SystemExit('No runs found')
    builds = {}
    for (label, variant), runs in collected.items():
        builds.setdefault(label, {})[variant] = {
            'runs': len(runs), 'metrics': summarize(runs),
            'problems': problems[(label, variant)]}
    environment_info = {'batches': ', '.join(d.name for d in directories)}
    if scopes:
        environment_info['memory scope, over the runs that recorded it'] = (
            f'peak {max(s["peak_mb"] for s in scopes)} MB, '
            f'cap hits {sum(s["cap_hits"] for s in scopes)}, '
            f'OOM kills {sum(s["oom_kills"] for s in scopes)}, {len(scopes)} runs')
    results = {'when': 'pooled', 'environment': environment_info, 'builds': builds}
    out.mkdir(parents=True, exist_ok=True)
    (out / 'results.json').write_text(json.dumps(results, indent=1))
    (out / 'report.md').write_text(report_text(results))
    print(f'report: {out / "report.md"}\nresults: {out / "results.json"}')


def report_text(results):
    lines = [f'# Sharpr baseline {results["when"]}', '']
    for key, value in results['environment'].items():
        lines.append(f'- {key}: {value}')
    for label, variants in results['builds'].items():
        for variant, data in variants.items():
            lines += ['', f'## {label}: {variant} ({data["runs"]} runs)', '',
                      '| metric | median | min | max | spread | limit |',
                      '| --- | ---: | ---: | ---: | ---: | ---: |']
            for name, s in data['metrics'].items():
                lines.append(f'| {name} | {s["median"]} | {s["min"]} | {s["max"]} '
                             f'| {s["spread"]} | {s["limit"]} |')
            if data['problems']:
                lines += ['', 'Problems:'] + [f'- {p}' for p in data['problems']]
    return '\n'.join(lines) + '\n'


def compare(base, new):
    """Prints `new` against the limits of `base`; returns the failures."""
    failures = 0
    for variant, data in new.items():
        if variant not in base:
            continue
        print(f'\n{variant}')
        for name, s in data['metrics'].items():
            before = base[variant]['metrics'].get(name)
            if before is None:
                continue
            over = s['median'] > before['limit']
            failures += over
            print(f'  {"FAIL" if over else "ok  "} {name:<40} {before["median"]:>9} -> '
                  f'{s["median"]:>9}  (limit {before["limit"]})')
    return failures


# ---------------------------------------------------------------------------

def build_binary(out):
    print('Building the release binary with the bench-script feature...')
    wait_for_memory()
    subprocess.run([*MEMORY_SCOPE, 'cargo', 'build', '--release', '--locked',
                    '--features', 'bench-script'], cwd=CRATE, check=True,
                   env=dict(os.environ, CARGO_BUILD_JOBS='4'))
    target = out / 'sharpr'
    out.mkdir(parents=True, exist_ok=True)
    # The process name must stay `sharpr`.
    shutil.copy2(CRATE / 'target/release/sharpr', target)
    return target


def library_stamps(library):
    """Size and modified time of every image under the library's roots."""
    stamps = {}
    for root in (library['root'], *library.get('extra_roots', [])):
        for directory, _, names in os.walk(root):
            for name in names:
                path = os.path.join(directory, name)
                if Path(name).suffix.lower().lstrip('.') in IMAGE_TYPES:
                    info = os.lstat(path)
                    stamps[path] = (info.st_size, info.st_mtime_ns)
    return stamps


def environment(binaries):
    def output(*command):
        return subprocess.run(command, capture_output=True, text=True, cwd=REPO).stdout.strip()

    commit = output('git', 'rev-parse', '--short', 'HEAD')
    if output('git', 'status', '--porcelain'):
        commit += ' (with uncommitted changes)'
    return {
        'machine': os.uname().nodename,
        'checkout': commit or 'not a checkout',
        'binaries': ', '.join(
            f'{k}={v} (sha256 {hashlib.sha256(v.read_bytes()).hexdigest()[:12]})'
            for k, v in binaries.items()),
        'kernel': os.uname().release,
        'processors': os.cpu_count(),
        'display': 'headless Mutter 1920x1080, GSK cairo renderer (tools/gtk-offscreen.py)',
        'load_average_at_start': ' '.join(f'{v:.2f}' for v in os.getloadavg()),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--out', type=Path, default=REPO / '.tmp/baselines')
    parser.add_argument('--reps', type=int, default=3)
    parser.add_argument('--variants', default=','.join(VARIANTS))
    parser.add_argument('--binary', action='append', default=[], metavar='LABEL=PATH',
                        help='measure these builds instead of building; repeat to pair them')
    parser.add_argument('--reprepare', action='store_true',
                        help='copy the library data and fixtures again')
    parser.add_argument('--prepare-only', action='store_true')
    parser.add_argument('--pool', nargs='+', type=Path, metavar='RUNS_DIR',
                        help='report several finished batches together')
    parser.add_argument('--compare', nargs=2, type=Path, metavar=('BASE', 'NEW'),
                        help='check one results.json against another’s limits')
    args = parser.parse_args()

    if args.compare:
        base, new = (json.loads(p.read_text())['builds'] for p in args.compare)
        return 1 if compare(next(iter(base.values())), next(iter(new.values()))) else 0

    out = args.out.resolve()
    if '.tmp' not in out.parts:
        raise SystemExit('--out must lie under a .tmp directory')
    if args.pool:
        pool([d.resolve() for d in args.pool], out / 'pooled')
        return 0
    variants = [v for v in args.variants.split(',') if v]
    if set(variants) - set(VARIANTS):
        raise SystemExit(f'Variants are {", ".join(VARIANTS)}')
    if subprocess.run(['pgrep', '-x', 'sharpr'], capture_output=True).returncode == 0:
        raise SystemExit('Sharpr is running; close it so the numbers are not disturbed.')

    out.mkdir(parents=True, exist_ok=True)
    if args.binary:
        binaries = {}
        for item in args.binary:
            label, _, path = item.partition('=')
            copy = out / 'builds' / label / 'sharpr'
            copy.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(path, copy)
            binaries[label] = copy
    else:
        binaries = {'main': build_binary(out)}
    schemas = out / 'schemas'
    schemas.mkdir(exist_ok=True)
    subprocess.run(['glib-compile-schemas', f'--targetdir={schemas}', str(CRATE / 'data')],
                   check=True)

    primed = out / 'template' / 'primed'
    plan = prepare(out, args.reprepare)
    before = library_stamps(plan['library'])
    if not primed.is_file():
        print('Priming the copy (index and thumbnails); this can take a while...')
        run_app(next(iter(binaries.values())), schemas, out / 'template',
                priming_session(plan), plan, out / 'runs' / 'prime', 7200)
        primed.write_text(plan['prepared'])
    if args.prepare_only:
        return 0

    stamp = time.strftime('%Y%m%d-%H%M%S')
    runs_dir = out / 'runs' / stamp
    collected = {label: {v: [] for v in variants} for label in binaries}
    problems = {label: {v: [] for v in variants} for label in binaries}
    environment_info = environment(binaries)
    for rep in range(1, args.reps + 1):
        for variant in variants:
            # Alternate the order, so neither build always runs second.
            order = list(binaries) if rep % 2 else list(binaries)[::-1]
            for label in order:
                run_dir = runs_dir / f'{label}-{variant}-{rep}'
                print(f'run {rep}/{args.reps}: {label} {variant}', flush=True)
                state = fresh_state(out, run_dir, variant)
                try:
                    events, meta = run_app(binaries[label], schemas, state,
                                           session(plan, variant), plan, run_dir, 1500)
                finally:
                    # The copies are large and rebuildable; the logs are kept.
                    shutil.rmtree(state, ignore_errors=True)
                values, found, notes = metrics(events, meta)
                (run_dir / 'metrics.json').write_text(
                    json.dumps({'metrics': values, 'problems': found, 'notes': notes}, indent=1))
                collected[label][variant].append(values)
                problems[label][variant] += [f'run {rep}: {p}' for p in found]

    after = library_stamps(plan['library'])
    changed = sorted(set(before.items()) ^ set(after.items()))
    environment_info['library images changed during the runs'] = len({p for p, _ in changed})
    results = {
        'when': stamp,
        'environment': environment_info,
        'plan': {k: plan[k] for k in ('prepared', 'start', 'switch', 'fixtures')},
        'builds': {label: {v: {'runs': len(collected[label][v]),
                               'metrics': summarize(collected[label][v]),
                               'problems': problems[label][v]}
                           for v in variants}
                   for label in binaries},
    }
    (runs_dir / 'results.json').write_text(json.dumps(results, indent=1))
    (runs_dir / 'report.md').write_text(report_text(results))
    print(f'\nreport: {runs_dir / "report.md"}\nresults: {runs_dir / "results.json"}')
    labels = list(binaries)
    if len(labels) == 2:
        return 1 if compare(results['builds'][labels[0]], results['builds'][labels[1]]) else 0
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
