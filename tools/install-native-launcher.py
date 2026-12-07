#!/usr/bin/env python3
"""Install a committed release build with its own GSettings schema.

The desktop launcher follows ~/.local/opt/sharpr/current. Earlier installs
stay available for rollback by repointing that link.
"""

import argparse
import datetime
import fcntl
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / 'sharpr'
SCHEMA = 'io.github.hebbihebb.Sharpr.gschema.xml'
ICON = 'io.github.hebbihebb.Sharpr.png'


def git(*args):
    return subprocess.check_output(['git', '-C', ROOT, *args])


def check_libraries(binary):
    result = subprocess.run(['ldd', '-r', binary], capture_output=True, text=True,
                            env={**os.environ, 'LC_ALL': 'C'})
    output = result.stdout + result.stderr
    if result.returncode or 'not found' in output or 'undefined symbol' in output:
        raise SystemExit(f'The remote build needs libraries unavailable here.\n{output}')


def desktop_quote(value):
    return '"' + str(value).replace('\\', '\\\\').replace('"', '\\"').replace('`', '\\`').replace('$', '\\$') + '"'


def register_launcher(current, commit):
    icon_dir = Path.home() / '.local/share/icons/hicolor/512x512/apps'
    icon_dir.mkdir(parents=True, exist_ok=True)
    (icon_dir / ICON).write_bytes(git('show', f'{commit}:sharpr/data/{ICON}'))

    applications = Path.home() / '.local/share/applications'
    applications.mkdir(parents=True, exist_ok=True)
    # Keep the existing filename so an upgrade does not leave a second launcher.
    (applications / 'sharpr-dev.desktop').write_text(
        '[Desktop Entry]\nName=Sharpr\nGenericName=Image Viewer\n'
        'Comment=Find, curate and prepare wallpaper-grade images\n'
        f'Exec=env {desktop_quote("GSETTINGS_SCHEMA_DIR=" + str(current / "schemas"))} '
        f'{desktop_quote(current / "sharpr")}\n'
        f'TryExec={current / "sharpr"}\n'
        'Icon=io.github.hebbihebb.Sharpr\nTerminal=false\nType=Application\n'
        'Categories=Graphics;Viewer;GNOME;GTK;\n'
        'StartupWMClass=io.github.hebbihebb.Sharpr\nKeywords=images;photos;viewer;wallpapers;\n'
    )
    if shutil.which('update-desktop-database'):
        subprocess.run(['update-desktop-database', applications], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--remote', metavar='HOST', help='build the release on this SSH host')
    parser.add_argument('--prefix', type=Path, metavar='DIR',
                        help='install under DIR without registering a desktop launcher')
    args = parser.parse_args()

    if git('status', '--porcelain', '--untracked-files=all'):
        raise SystemExit('Commit or stash changes first: the installed build must match a commit.')
    commit = git('rev-parse', 'HEAD').decode().strip()
    short = commit[:7]
    opt = args.prefix.expanduser().resolve() if args.prefix else Path.home() / '.local/opt/sharpr'
    opt.mkdir(parents=True, exist_ok=True)
    dest = opt / short
    current = opt / 'current'

    with (opt / '.install.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        with tempfile.TemporaryDirectory(prefix='.install-', dir=opt) as temp:
            staging = Path(temp)
            if dest.exists() or dest.is_symlink():
                marker = dest / 'COMMIT'
                if (dest.is_symlink() or not marker.is_file()
                        or marker.read_text().splitlines()[:1] != [commit]
                        or not (dest / 'sharpr').is_file()
                        or not (dest / 'schemas/gschemas.compiled').is_file()):
                    raise SystemExit(f'Existing install at {dest} is incomplete or belongs to another commit.')
                print(f'Using existing install for {commit} at {dest}')
            else:
                candidate = staging / short
                schemas = candidate / 'schemas'
                schemas.mkdir(parents=True)
                binary = candidate / 'sharpr'
                if args.remote:
                    subprocess.run([ROOT / 'tools/gigabyte.sh', '--host', args.remote,
                                    '--release', binary, commit], check=True)
                    check_libraries(binary)
                else:
                    subprocess.run(['cargo', 'build', '--release', '--locked'], cwd=APP, check=True)
                    if (git('rev-parse', 'HEAD').decode().strip() != commit
                            or git('status', '--porcelain', '--untracked-files=all')):
                        raise SystemExit('The checkout changed during the local release build.')
                    target = APP / os.environ.get('CARGO_TARGET_DIR', 'target')
                    shutil.copy2(target / 'release/sharpr', binary)

                (schemas / SCHEMA).write_bytes(git('show', f'{commit}:sharpr/data/{SCHEMA}'))
                subprocess.run(['glib-compile-schemas', '--strict', schemas], check=True)
                subject = git('log', '-1', '--format=%s', commit).decode().strip()
                installed = datetime.datetime.now().isoformat(timespec='seconds')
                (candidate / 'COMMIT').write_text(f'{commit}\n{subject}\ninstalled {installed}\n')
                candidate.rename(dest)

            if args.prefix is None:
                register_launcher(current, commit)
            link = staging / 'current'
            link.symlink_to(short)
            os.replace(link, current)
    print(f'Installed {short} to {dest}. Active binary is {current / "sharpr"}')


if __name__ == '__main__':
    main()
