#!/usr/bin/env python3
"""Installer contract tests: ONLY inside a disposable root container.

Real filesystem installs/ownership, mocked toolchain and systemd commands.
Never invokes a real service manager or contacts a broker. Unit parsing and
Rust/application tests are separate checks, not simulated successes here.
"""
import os
import pwd
import grp
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
STUB = r'''#!/usr/bin/env python3
import os
from pathlib import Path
import subprocess
import sys
name = Path(sys.argv[0]).name
args = sys.argv[1:]
with open(os.environ['MQTTX_TEST_LOG'], 'a') as log:
    log.write(name + ' ' + ' '.join(args) + '\n')
if name in ('cargo', 'rustc'):
    if args == ['--version']:
        print(name, os.environ.get('MQTTX_TEST_' + name.upper(), '1.88.0'), '(test double)')
    else:
        assert name == 'cargo'
        assert args[:3] == ['build', '--release', '--locked']
        if os.environ.get('MQTTX_TEST_FAIL') == 'build':
            sys.exit(31)
        target = Path(args[args.index('--target-dir') + 1]) / 'release'
        target.mkdir(parents=True, exist_ok=True)
        binary = target / 'mqttxchange'
        binary.write_text('#!/bin/sh\nset -eu\ntest -r "$2"\ntest -r "$4"\n')
        binary.chmod(0o755)
elif name == 'systemctl':
    if args == ['daemon-reload'] and os.environ.get('MQTTX_TEST_UNINSTALL') == '1':
        assert not Path('/etc/systemd/system/mqttxchange.service').exists()
        assert not Path('/etc/systemd/system/mqttxchange.service.d').exists()
        assert Path('/usr/local/bin/mqttxchange').is_file()
    if args == ['--version']:
        print('systemd 237')
    elif args[0] == 'is-active' and os.environ.get('MQTTX_TEST_FAIL') == 'active':
        sys.exit(3)
    elif args[0] in ('stop', 'disable'):
        failure = os.environ.get('MQTTX_TEST_FAIL')
        if failure == 'absent':
            message = ('Failed to stop mqttxchange.service: Unit mqttxchange.service not loaded.'
                       if args[0] == 'stop' else
                       'Failed to disable unit: Unit file mqttxchange.service does not exist.')
            print(message, file=sys.stderr)
            sys.exit(5)
        if failure == args[0]:
            print('test double: service manager operation failed', file=sys.stderr)
            sys.exit(42)
    elif args == ['daemon-reload'] and os.environ.get('MQTTX_TEST_FAIL') == 'reload':
        sys.exit(43)
elif name == 'systemd-run':
    assert '--wait' in args and '--pipe' in args
    user = os.environ.get('MQTTX_TEST_USER', 'mqttxchange')
    group = os.environ.get('MQTTX_TEST_GROUP', 'mqttxchange')
    assert '--property=User=' + user in args and '--property=Group=' + group in args
    assert any(a.startswith('--property=EnvironmentFile=-/') for a in args)
    if args[-1] == '--probe' and os.environ.get('MQTTX_TEST_FAIL') == 'probe':
        sys.exit(32)
    command = args[args.index('--') + 1:]
    sys.exit(subprocess.call(['/usr/sbin/runuser', '-u', user, '-g', group, '--', *command]))
elif name not in ('systemd-analyze', 'journalctl'):
    sys.exit('unexpected test double')
'''


class InstallTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='mqttx-packaging-')
        self.base = Path(self.temp.name)
        self.base.chmod(0o755)
        self.repo = self.base / 'repo'
        self.repo.mkdir(mode=0o755)
        shutil.copytree(ROOT / 'packaging', self.repo / 'packaging',
                        ignore=shutil.ignore_patterns('.install.lock'))
        shutil.copytree(ROOT / 'examples', self.repo / 'examples')
        shutil.copy(ROOT / 'Cargo.toml', self.repo / 'Cargo.toml')
        self.bin = self.base / 'bin'
        self.bin.mkdir()
        # cc and cmake are presence-only checks in the installer (command -v), so the
        # doubles are never executed; the catch-all in STUB stays the loud failure if
        # a future change actually invokes one.
        for name in ('cargo', 'rustc', 'cc', 'cmake', 'systemctl', 'systemd-run',
                     'systemd-analyze', 'journalctl'):
            path = self.bin / name
            path.write_text(STUB)
            path.chmod(0o755)
        self.log = self.base / 'calls'
        self.env = dict(os.environ, PATH=f'{self.bin}:/usr/sbin:/usr/bin:/sbin:/bin',
                        MQTTX_TEST_LOG=str(self.log))
        # Persistent /etc location is intentionally unlike the rejected /tmp tree.
        self.config = Path('/etc') / self.base.name
        self.installer = self.repo / 'packaging/install.sh'
        self.dropin = Path('/etc/systemd/system/mqttxchange.service.d/10-user.conf')
        self.dropin.unlink(missing_ok=True)

    def tearDown(self):
        self.dropin.unlink(missing_ok=True)
        if self.config.exists():
            shutil.rmtree(self.config)
        self.temp.cleanup()

    def run_install(self, *args, rc=0):
        result = subprocess.run(['bash', str(self.installer), '--config-dir', str(self.config), *args],
                                env=self.env, text=True, capture_output=True, timeout=20)
        self.assertEqual(result.returncode, rc, result.stdout + result.stderr)
        return result

    def calls(self):
        return self.log.read_text() if self.log.exists() else ''

    def test_dry_run_has_no_side_effects(self):
        result = self.run_install('--dry-run')
        self.assertIn('dry-run complete', result.stdout)
        self.assertIn('--release --locked', result.stdout)
        self.assertIn(str(self.config), result.stdout)
        self.assertEqual(self.calls().splitlines(), ['cargo --version', 'rustc --version'])
        self.assertFalse(self.config.exists())
        self.assertFalse((self.repo / 'target').exists())
        self.assertFalse((self.repo / 'packaging/.install.lock').exists())

    def test_each_tool_must_meet_msrv_before_build(self):
        for tool in ('CARGO', 'RUSTC'):
            with self.subTest(tool=tool):
                self.env[f'MQTTX_TEST_{tool}'] = '1.87.9'
                result = self.run_install(rc=1)
                self.assertIn('must be a stable release >= 1.88', result.stderr)
                self.assertNotIn('cargo build', self.calls())
                self.assertFalse(self.config.exists())
                del self.env[f'MQTTX_TEST_{tool}']

    def test_build_tools_checked_before_build(self):
        """A missing C compiler or CMake is named at stage=toolchain, not inside cargo."""
        for name, wanted in (('cc', 'build-essential'), ('cmake', 'apt-get install cmake')):
            with self.subTest(tool=name):
                (self.bin / name).unlink()
                # Precondition: the double was the only one on PATH. If the container
                # ever ships a real toolchain this test proves nothing, so say so.
                found = shutil.which(name, path=self.env['PATH'])
                self.assertIsNone(found, f'INCONCLUSIVE: a real {name} at {found} masks the check')
                result = self.run_install(rc=1)
                self.assertIn(wanted, result.stderr)
                self.assertIn('during toolchain', result.stderr)
                self.assertNotIn('cargo build', self.calls())
                self.assertFalse(self.config.exists())
                self.assertFalse((self.repo / 'target').exists())
                (self.bin / name).write_text(STUB)
                (self.bin / name).chmod(0o755)

    def test_admin_tools_found_without_sbin_on_path(self):
        """groupadd and useradd live in /usr/sbin, which a non-root PATH omits.

        This harness normally injects /usr/sbin into PATH, which is exactly why the
        suite could not see the real failure: on debian/bookworm64 an ordinary user
        gets PATH=/usr/local/bin:/usr/bin:/bin:/usr/games and the installer aborted
        at stage=prerequisites with "missing required command: groupadd".
        """
        stripped = [d for d in self.env['PATH'].split(':') if d not in ('/usr/sbin', '/sbin')]
        # Precondition: without the sbin directories the tools really are unreachable,
        # or this test would pass whether or not the fix is present.
        found = shutil.which('groupadd', path=':'.join(stripped))
        self.assertIsNone(found, f'INCONCLUSIVE: groupadd reachable at {found} without /usr/sbin')
        self.env['PATH'] = ':'.join(stripped)
        result = self.run_install()
        self.assertNotIn('missing required command', result.stderr)
        self.assertIn('install: PASS', result.stdout)

    def test_prerelease_rejected(self):
        self.env['MQTTX_TEST_RUSTC'] = '1.88.0-nightly'
        self.run_install('--dry-run', rc=1)
        self.assertNotIn('cargo build', self.calls())

    def test_bad_arguments(self):
        for args in (('--config-dir',), ('--unknown',), ('--config-dir', '/tmp/config'),
                     ('--config-dir', '/etc/a b'), ('--config-dir', '/etc/../etc/a'),
                     ('--config-dir', '/etc/%n'), ('--user',), ('--group',),
                     ('--user', '-bad'), ('--group', 'a b'), ('--user', '0'),
                     ('--user', 'a\nUser=bad'), ('--group', '%n')):
            with self.subTest(args=args):
                self.run_install(*args, rc=1)
        self.assertEqual(self.calls(), '')

    def test_build_failure_precedes_config_writes(self):
        self.env['MQTTX_TEST_FAIL'] = 'build'
        result = self.run_install(rc=31)
        self.assertIn('FAILED during build', result.stderr)
        self.assertFalse(self.config.exists())
        self.assertNotIn('systemd-run', self.calls())

    def test_seed_preserve_render_and_verify(self):
        self.run_install()
        uid = int(subprocess.check_output(['id', '-u', 'mqttxchange'], text=True))
        gid = int(subprocess.check_output(['getent', 'group', 'mqttxchange'], text=True).split(':')[2])
        for name in ('brokers', 'rules'):
            path = self.config / f'{name}.yaml'
            self.assertEqual(path.read_bytes(), (ROOT / 'examples' / f'{name}.example.yaml').read_bytes())
            st = path.stat()
            self.assertEqual((st.st_mode & 0o777, st.st_uid, st.st_gid), (0o640, uid, gid))
        (self.config / 'rules.yaml').write_text('# operator edit\n')
        before = (self.config / 'rules.yaml').stat()
        self.run_install()
        after = (self.config / 'rules.yaml').stat()
        self.assertEqual((self.config / 'rules.yaml').read_text(), '# operator edit\n')
        self.assertEqual((before.st_mode, before.st_uid, before.st_gid, before.st_ino),
                         (after.st_mode, after.st_uid, after.st_gid, after.st_ino))
        unit = Path('/etc/systemd/system/mqttxchange.service').read_text()
        self.assertIn(f'EnvironmentFile=-{self.config}/mqttxchange.env', unit)
        self.assertIn(f'--brokers {self.config}/brokers.yaml', unit)
        self.assertIn('--status-file /var/lib/mqttxchange/status.yaml', unit)
        self.assertIn('StateDirectory=mqttxchange', unit)
        calls = self.calls()
        self.assertLess(calls.index('--probe'), calls.index('systemctl daemon-reload'))
        self.assertIn('systemctl enable --now mqttxchange.service', calls)
        self.assertIn('systemctl restart mqttxchange.service', calls)
        self.assertIn('systemctl is-active --quiet mqttxchange.service', calls)
        self.assertEqual(calls.count(' --check\n'), 4)
        self.assertEqual(calls.count(' --probe\n'), 4)

    def test_probe_failure_never_activates(self):
        self.env['MQTTX_TEST_FAIL'] = 'probe'
        installed = Path('/usr/local/bin/mqttxchange')
        before = installed.read_bytes() if installed.exists() else None
        result = self.run_install(rc=32)
        self.assertIn('FAILED during candidate-validation', result.stderr)
        self.assertNotIn('systemctl daemon-reload', self.calls())
        self.assertEqual(installed.read_bytes() if installed.exists() else None, before)
        self.assertTrue((self.config / 'brokers.yaml').exists())

    def test_custom_user_dropin_and_upgrade_preserve_unit(self):
        self.env['MQTTX_TEST_USER'] = 'someoneelse'
        self.env['MQTTX_TEST_GROUP'] = 'servicegroup'
        source = (self.repo / 'packaging/mqttxchange.service').read_bytes()
        result = self.run_install('--dry-run', '--user', 'someoneelse', '--group', 'servicegroup')
        self.assertIn('User=someoneelse Group=servicegroup', result.stdout)
        self.assertFalse(self.dropin.exists())
        self.run_install('--user', 'someoneelse', '--group', 'servicegroup')
        expected = '[Service]\nUser=someoneelse\nGroup=servicegroup\n'
        self.assertEqual(self.dropin.read_text(), expected)
        self.assertEqual(self.dropin.stat().st_mode & 0o777, 0o644)
        installed = Path('/etc/systemd/system/mqttxchange.service').read_text()
        self.assertEqual(installed, source.decode().replace('/etc/mqttxchange', str(self.config)))
        self.assertEqual((self.repo / 'packaging/mqttxchange.service').read_bytes(), source)
        account = pwd.getpwnam('someoneelse')
        self.assertEqual(account.pw_shell, '/usr/sbin/nologin')
        self.assertEqual(account.pw_dir, '/nonexistent')
        self.assertFalse(Path(account.pw_dir).exists())
        group = grp.getgrnam('servicegroup')
        self.assertEqual((self.config / 'rules.yaml').stat().st_uid, account.pw_uid)
        self.assertEqual((self.config / 'rules.yaml').stat().st_gid, group.gr_gid)
        self.assertEqual(self.config.stat().st_gid, group.gr_gid)
        self.run_install()  # No flags on upgrade must preserve identity and files.
        self.assertEqual(self.dropin.read_text(), expected)
        self.assertEqual(pwd.getpwnam('someoneelse'), account)
        self.assertEqual(grp.getgrnam('servicegroup'), group)
        self.assertEqual(Path('/etc/systemd/system/mqttxchange.service').read_text(), installed)

    def test_user_only_and_group_only_are_independent(self):
        for flag, value, user, group in (
            ('--user', 'someoneelse', 'someoneelse', 'mqttxchange'),
            ('--group', 'servicegroup', 'mqttxchange', 'servicegroup'),
        ):
            with self.subTest(flag=flag):
                self.dropin.unlink(missing_ok=True)
                shutil.rmtree(self.config, ignore_errors=True)
                self.env.update(MQTTX_TEST_USER=user, MQTTX_TEST_GROUP=group)
                self.run_install(flag, value)
                self.assertEqual(self.dropin.read_text(), f'[Service]\nUser={user}\nGroup={group}\n')

    def test_existing_account_is_not_modified(self):
        subprocess.run(['groupadd', '--system', 'existinggroup'], check=True)
        subprocess.run(['useradd', '--system', '--no-create-home', '--gid', 'existinggroup',
                        '--home-dir', '/nonexistent', '--shell', '/bin/false', 'existinguser'], check=True)
        before = pwd.getpwnam('existinguser')
        self.env.update(MQTTX_TEST_USER='existinguser', MQTTX_TEST_GROUP='existinggroup')
        self.run_install('--user', 'existinguser', '--group', 'existinggroup')
        self.assertEqual(pwd.getpwnam('existinguser'), before)

    def test_invalid_managed_dropin_is_not_executed(self):
        self.dropin.parent.mkdir(parents=True, exist_ok=True)
        self.dropin.write_text('[Service]\nUser=$(touch /unexpected)\nGroup=mqttxchange\n')
        self.run_install('--dry-run', rc=1)
        self.assertFalse(Path('/unexpected').exists())
        self.assertEqual(self.calls(), '')

    def test_active_failure_is_not_success(self):
        self.env['MQTTX_TEST_FAIL'] = 'active'
        result = self.run_install(rc=3)
        self.assertIn('FAILED during post-install-verification', result.stderr)
        self.assertNotIn('install: PASS', result.stdout)

    def test_symlink_rejected_before_build(self):
        self.config.mkdir()
        (self.config / 'brokers.yaml').symlink_to(ROOT / 'examples/brokers.example.yaml')
        self.run_install(rc=1)
        self.assertNotIn('cargo build', self.calls())

    def test_wrappers(self):
        subprocess.run(['bash', str(self.repo / 'packaging/reload_config_mqttxchange.sh')],
                       env=self.env, check=True, capture_output=True)
        subprocess.run(['bash', str(self.repo / 'packaging/tail_log_mqttxchange.sh'), '--since', '1 day ago'],
                       env=self.env, check=True)
        self.assertIn('systemctl reload mqttxchange.service', self.calls())
        self.assertIn('journalctl --unit=mqttxchange.service --follow --lines=100 --since 1 day ago', self.calls())


class UninstallTests(unittest.TestCase):
    """The C13c uninstall contract: install first, then uninstall, then assert."""

    UNIT = Path('/etc/systemd/system/mqttxchange.service')
    DROPIN_DIR = Path('/etc/systemd/system/mqttxchange.service.d')
    DROPIN = DROPIN_DIR / '10-user.conf'
    BINARY = Path('/usr/local/bin/mqttxchange')
    HELPERS = (Path('/usr/local/bin/reload_config_mqttxchange.sh'),
               Path('/usr/local/bin/tail_log_mqttxchange.sh'))
    STATE = Path('/var/lib/mqttxchange')
    SNAPSHOT = STATE / 'status.yaml'

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='mqttx-packaging-')
        self.base = Path(self.temp.name)
        self.base.chmod(0o755)
        self.repo = self.base / 'repo'
        self.repo.mkdir(mode=0o755)
        shutil.copytree(ROOT / 'packaging', self.repo / 'packaging',
                        ignore=shutil.ignore_patterns('.install.lock'))
        shutil.copytree(ROOT / 'examples', self.repo / 'examples')
        shutil.copy(ROOT / 'Cargo.toml', self.repo / 'Cargo.toml')
        self.bin = self.base / 'bin'
        self.bin.mkdir()
        # cc and cmake are presence-only checks in the installer (command -v), so the
        # doubles are never executed; the catch-all in STUB stays the loud failure if
        # a future change actually invokes one.
        for name in ('cargo', 'rustc', 'cc', 'cmake', 'systemctl', 'systemd-run',
                     'systemd-analyze', 'journalctl'):
            path = self.bin / name
            path.write_text(STUB)
            path.chmod(0o755)
        self.log = self.base / 'calls'
        self.env = dict(os.environ, PATH=f'{self.bin}:/usr/sbin:/usr/bin:/sbin:/bin',
                        MQTTX_TEST_LOG=str(self.log))
        # Persistent /etc location is intentionally unlike the rejected /tmp tree.
        self.config = Path('/etc') / self.base.name
        self.installer = self.repo / 'packaging/install.sh'
        self.uninstaller = self.repo / 'packaging/uninstall.sh'
        self.dropin = Path('/etc/systemd/system/mqttxchange.service.d/10-user.conf')
        self.dropin.unlink(missing_ok=True)
        self.wipe()
        self.env.update(MQTTX_TEST_USER='someoneelse', MQTTX_TEST_GROUP='servicegroup')

    def wipe(self):
        """Reset to a host where nothing was ever installed."""
        for path in (self.UNIT, self.BINARY, *self.HELPERS):
            path.unlink(missing_ok=True)
        shutil.rmtree(self.DROPIN_DIR, ignore_errors=True)
        shutil.rmtree(self.STATE, ignore_errors=True)
        if self.config.is_symlink():
            self.config.unlink()
        elif self.config.exists():
            shutil.rmtree(self.config)
        users = {u.pw_name for u in pwd.getpwall()}
        for name in ('mqttxchange', 'someoneelse', 'existinguser'):
            if name in users:
                subprocess.run(['userdel', name], check=True, capture_output=True)
        groups = {g.gr_name for g in grp.getgrall()}
        for name in ('mqttxchange', 'servicegroup', 'existinggroup'):
            if name in groups:
                subprocess.run(['groupdel', name], check=True, capture_output=True)

    def tearDown(self):
        self.wipe()
        self.temp.cleanup()

    def run_install(self, *args, rc=0):
        result = subprocess.run(['bash', str(self.installer), '--config-dir', str(self.config), *args],
                                env=self.env, text=True, capture_output=True, timeout=20)
        self.assertEqual(result.returncode, rc, result.stdout + result.stderr)
        return result

    def run_uninstall(self, *args, rc=0):
        result = subprocess.run(['bash', str(self.uninstaller), '--config-dir', str(self.config), *args],
                                 env=dict(self.env, MQTTX_TEST_UNINSTALL='1'),
                                 text=True, capture_output=True, timeout=20)
        self.assertEqual(result.returncode, rc, result.stdout + result.stderr)
        return result

    def calls(self):
        return self.log.read_text() if self.log.exists() else ''

    def seed_state(self, user='someoneelse', group='servicegroup'):
        """What systemd's StateDirectory= plus a running service leave behind."""
        account = pwd.getpwnam(user)
        gid = grp.getgrnam(group).gr_gid
        self.STATE.mkdir(mode=0o750, parents=True, exist_ok=True)
        os.chown(self.STATE, account.pw_uid, gid)
        self.SNAPSHOT.write_text('all_time:\n  forwarded: 7\n')
        os.chmod(self.SNAPSHOT, 0o640)
        os.chown(self.SNAPSHOT, account.pw_uid, gid)
        (self.config / 'mqttxchange.env').write_text('# operator environment\n')
        (self.config / 'mqttxchange.env').chmod(0o600)

    def assert_installer_paths_gone(self):
        for path in (self.UNIT, self.DROPIN, self.DROPIN_DIR, self.BINARY, *self.HELPERS):
            self.assertFalse(os.path.lexists(path), path)

    def data_paths(self):
        return (self.config, self.config / 'brokers.yaml', self.config / 'rules.yaml',
                self.config / 'mqttxchange.env', self.STATE, self.SNAPSHOT)

    def snapshot(self, paths):
        result = {}
        for path in paths:
            st = path.lstat()
            result[path] = (path.read_bytes() if path.is_file() else None,
                            st.st_mtime_ns, st.st_mode, st.st_uid, st.st_gid, st.st_ino)
        return result

    def assert_data_gone(self):
        for path in self.data_paths():
            self.assertFalse(os.path.lexists(path), path)

    def assert_purge_list(self, output):
        for path in (*self.data_paths(), self.UNIT, self.DROPIN_DIR, self.DROPIN,
                     self.BINARY, *self.HELPERS):
            self.assertIn(f'uninstall: will delete {path}\n', output)
            self.assertLess(output.index(f'uninstall: will delete {path}\n'),
                            output.index('uninstall: removed'))

    def test_row_1_default_uninstall_keeps_user_data(self):
        self.run_install('--user', 'someoneelse', '--group', 'servicegroup')
        self.assertTrue(self.DROPIN.exists())  # the drop-in is installed so its removal is real
        (self.config / 'rules.yaml').write_text('# operator edit\n')
        self.seed_state(user='someoneelse', group='servicegroup')
        snapshot_before = self.SNAPSHOT.read_bytes()
        stat_before = self.SNAPSHOT.stat()
        before = self.snapshot(self.data_paths())
        account = pwd.getpwnam('someoneelse')
        group = grp.getgrnam('servicegroup')
        self.log.write_text('')
        result = self.run_uninstall()
        self.assert_installer_paths_gone()
        self.assertEqual(self.snapshot(self.data_paths()), before)
        self.assertEqual(pwd.getpwnam('someoneelse'), account)
        self.assertEqual(grp.getgrnam('servicegroup'), group)
        for path in (self.UNIT, self.DROPIN, self.DROPIN_DIR, self.BINARY, *self.HELPERS,
                     self.config, self.STATE):
            self.assertIn(str(path), result.stdout)
        # Kept: config directory and both YAML files, byte-identical.
        self.assertTrue(self.config.is_dir())
        self.assertEqual((self.config / 'brokers.yaml').read_bytes(),
                         (ROOT / 'examples/brokers.example.yaml').read_bytes())
        self.assertEqual((self.config / 'rules.yaml').read_bytes(), b'# operator edit\n')
        # Kept: state directory and the snapshot with its all-time counters.
        self.assertTrue(self.STATE.is_dir())
        self.assertEqual(self.SNAPSHOT.read_bytes(), snapshot_before)
        stat_after = self.SNAPSHOT.stat()
        self.assertEqual((stat_after.st_mode, stat_after.st_mtime, stat_after.st_ino),
                         (stat_before.st_mode, stat_before.st_mtime, stat_before.st_ino))
        # Kept: the service account, passwd and group entries.
        pwd.getpwnam('someoneelse')
        grp.getgrnam('servicegroup')
        calls = self.calls()
        self.assertIn('systemctl stop mqttxchange.service', calls)
        self.assertIn('systemctl disable mqttxchange.service', calls)
        self.assertIn('systemctl daemon-reload', calls)

        self.assertEqual(calls.splitlines(), ['systemctl stop mqttxchange.service',
                                             'systemctl disable mqttxchange.service',
                                             'systemctl daemon-reload'])
        print('contract row 1: PASS (artifacts gone; config, snapshot bytes/metadata and passwd/group preserved)')

    def test_row_2_purge_also_removes_config_and_state(self):
        self.run_install('--user', 'someoneelse', '--group', 'servicegroup')
        self.assertTrue(self.DROPIN.is_file())
        self.seed_state()
        result = self.run_uninstall('--purge')
        self.assert_installer_paths_gone()
        self.assert_data_gone()
        self.assert_purge_list(result.stdout)
        # The account survives even a purge.
        pwd.getpwnam('someoneelse')
        grp.getgrnam('servicegroup')
        print('contract row 2: PASS (artifacts/config/state gone; passwd/group preserved; purge paths listed first)')

    def test_row_3_remove_user_deletes_account_keeps_data(self):
        self.run_install('--user', 'someoneelse', '--group', 'servicegroup')
        self.assertTrue(self.DROPIN.is_file())
        (self.config / 'rules.yaml').write_text('# operator edit\n')
        self.seed_state(user='someoneelse', group='servicegroup')
        before = self.snapshot(self.data_paths())
        self.run_uninstall('--remove-user')
        self.assert_installer_paths_gone()
        self.assertEqual(self.snapshot(self.data_paths()), before)
        # The account's passwd and group entries are gone.
        with self.assertRaises(KeyError):
            pwd.getpwnam('someoneelse')
        with self.assertRaises(KeyError):
            grp.getgrnam('servicegroup')
        # The user's data survives byte-for-byte.
        self.assertTrue(self.config.is_dir())
        self.assertEqual((self.config / 'brokers.yaml').read_bytes(),
                         (ROOT / 'examples/brokers.example.yaml').read_bytes())
        self.assertEqual((self.config / 'rules.yaml').read_bytes(), b'# operator edit\n')
        self.assertTrue(self.STATE.is_dir())
        self.assertTrue(self.SNAPSHOT.exists())

        print('contract row 3: PASS (artifacts/passwd/group gone; config/state bytes and metadata preserved)')

    def test_row_4_purge_and_remove_user_removes_everything(self):
        self.run_install('--user', 'someoneelse', '--group', 'servicegroup')
        self.assertTrue(self.DROPIN.is_file())
        self.seed_state(user='someoneelse', group='servicegroup')
        result = self.run_uninstall('--purge', '--remove-user')
        self.assert_data_gone()
        self.assert_installer_paths_gone()
        self.assert_purge_list(result.stdout)
        for path in (self.UNIT, self.DROPIN, self.DROPIN_DIR, self.BINARY, *self.HELPERS,
                     self.config, self.STATE):
            self.assertFalse(path.exists(), path)
        with self.assertRaises(KeyError):
            pwd.getpwnam('someoneelse')
        with self.assertRaises(KeyError):
            grp.getgrnam('servicegroup')
        print('contract row 4: PASS (artifacts/config/state/passwd/group gone)')

    def test_row_5_dry_runs_touch_nothing(self):
        self.run_install('--user', 'someoneelse', '--group', 'servicegroup')
        (self.config / 'rules.yaml').write_text('# operator edit\n')
        self.seed_state(user='someoneelse', group='servicegroup')
        watched = (self.UNIT, self.DROPIN, self.DROPIN_DIR, self.BINARY, *self.HELPERS,
                   *self.data_paths(), Path('/etc/passwd'), Path('/etc/group'),
                   Path('/etc/shadow'), Path('/etc/gshadow'))
        before = self.snapshot(watched)
        self.log.write_text('')  # only the uninstall's own calls from here on
        for args in (('--dry-run',), ('--purge', '--dry-run'), ('--remove-user', '--dry-run'),
                     ('--purge', '--remove-user', '--dry-run')):
            with self.subTest(args=args):
                result = self.run_uninstall(*args)
                self.assertIn('dry-run complete', result.stdout)
                self.assertEqual(self.snapshot(watched), before)
                if '--purge' in args:
                    for path in self.data_paths():
                        self.assertIn(f'uninstall: will delete {path}\n', result.stdout)
        self.assertTrue(self.DROPIN_DIR.is_dir())
        self.assertTrue(self.config.is_dir())
        self.assertTrue(self.STATE.is_dir())
        pwd.getpwnam('someoneelse')
        grp.getgrnam('servicegroup')
        # A dry run must not touch the service manager at all.
        self.assertNotIn('systemctl', self.calls())
        print('contract row 5: PASS (all dry-run variants preserve bytes, mtime_ns, mode, ownership, inode and accounts)')

    def test_row_6_default_uninstall_is_idempotent(self):
        self.run_install('--user', 'someoneelse', '--group', 'servicegroup')
        self.assertTrue(self.DROPIN.is_file())
        self.seed_state()
        before = self.snapshot(self.data_paths())
        first = self.run_uninstall()
        self.assertEqual(first.returncode, 0)
        self.assert_installer_paths_gone()
        self.assertEqual(self.snapshot(self.data_paths()), before)
        self.log.write_text('')
        second = self.run_uninstall()
        self.assertEqual(second.returncode, 0)
        self.assert_installer_paths_gone()
        self.assertEqual(self.snapshot(self.data_paths()), before)
        self.assertEqual(self.calls(), '')
        noise = second.stdout + second.stderr
        self.assertNotIn('No such file', noise)
        self.assertNotIn('FAILED', noise)
        # What a default uninstall keeps survives a second run too.
        self.assertTrue((self.config / 'brokers.yaml').exists())
        self.assertTrue(self.SNAPSHOT.exists())
        pwd.getpwnam('someoneelse')
        grp.getgrnam('servicegroup')
        print('contract row 6: PASS (both exits 0; second removal quiet; retained data/accounts unchanged)')

    def test_row_7_default_uninstall_on_bare_host_exits_zero(self):
        # setUp wiped every installer path: nothing was ever installed.
        self.assert_installer_paths_gone()
        self.assert_data_gone()
        for lookup in (pwd.getpwnam, grp.getgrnam):
            with self.assertRaises(KeyError):
                lookup('mqttxchange')
        result = self.run_uninstall()
        noise = result.stdout + result.stderr
        self.assertNotIn('No such file', noise)
        self.assertNotIn('Traceback', noise)
        self.assertNotIn('FAILED', noise)
        self.assertFalse(self.config.exists())
        self.assertFalse(self.UNIT.exists())
        self.assert_installer_paths_gone()
        self.assert_data_gone()
        self.assertEqual(self.calls(), '')
        self.assertEqual(result.stderr, '')
        print('contract row 7: PASS (bare host exit 0; no service calls, traceback or missing-file error)')

    def test_dry_run_install_uninstall_install_round_trip(self):
        self.run_install('--user', 'someoneelse', '--group', 'servicegroup')
        self.seed_state()
        # Non-secret example fixtures: allow a new default account to validate
        # them on reinstall without changing their ownership or file modes then.
        for name in ('brokers.yaml', 'rules.yaml'):
            (self.config / name).chmod(0o644)
        watched = (self.UNIT, self.DROPIN, self.DROPIN_DIR, self.BINARY, *self.HELPERS,
                   *self.data_paths(), Path('/etc/passwd'), Path('/etc/group'))
        before = self.snapshot(watched)
        self.log.write_text('')
        for name, action in (('install', self.run_install), ('uninstall', self.run_uninstall),
                             ('install', self.run_install)):
            result = action('--dry-run')
            self.assertIn('dry-run complete', result.stdout)
            self.assertEqual(self.snapshot(watched), before)
            print(f'--- {name} --dry-run (toolchain/service-manager doubles) ---\n{result.stdout}', end='')
        self.assertEqual(self.calls().splitlines(), ['cargo --version', 'rustc --version'] * 2)
        print('dry-run round trip: PASS (install -> uninstall -> install; no writes or service actions)')
        self.run_uninstall()
        self.assert_installer_paths_gone()
        self.assertEqual(self.snapshot(self.data_paths()), {p: before[p] for p in self.data_paths()})
        self.env.update(MQTTX_TEST_USER='mqttxchange', MQTTX_TEST_GROUP='mqttxchange')
        self.run_install()
        self.assertFalse(self.DROPIN_DIR.exists())
        for path in (self.UNIT, self.BINARY, *self.HELPERS):
            self.assertTrue(path.is_file(), path)
        # install updates the directory's group, but must preserve every data file.
        files = tuple(p for p in self.data_paths() if p != self.config)
        self.assertEqual(self.snapshot(files), {p: before[p] for p in files})
        self.assertIn('User=mqttxchange\nGroup=mqttxchange', self.UNIT.read_text())
        pwd.getpwnam('someoneelse')
        grp.getgrnam('servicegroup')
        print('filesystem round trip: PASS (default reinstall has no stale drop-in; user files/counters preserved)')

    def test_missing_service_tolerated_but_real_failures_propagate(self):
        self.run_install('--user', 'someoneelse', '--group', 'servicegroup')
        self.seed_state()
        before = self.snapshot(self.data_paths())
        for action, rc in (('stop', 42), ('disable', 42), ('reload', 43)):
            with self.subTest(action=action):
                self.env['MQTTX_TEST_FAIL'] = action
                self.run_uninstall(rc=rc)
                self.assertEqual(self.snapshot(self.data_paths()), before)
                self.assertTrue(self.BINARY.exists())
        del self.env['MQTTX_TEST_FAIL']
        self.run_install('--user', 'someoneelse', '--group', 'servicegroup')
        self.env['MQTTX_TEST_FAIL'] = 'absent'
        self.run_uninstall()
        self.assert_installer_paths_gone()
        self.assertEqual(self.snapshot(self.data_paths()), before)

    def test_purge_symlink_validation_is_identical_in_dry_run(self):
        self.run_install('--user', 'someoneelse', '--group', 'servicegroup')
        self.seed_state()
        self.log.write_text('')
        before = self.snapshot(self.data_paths())
        destination = self.config.with_name(self.config.name + '-real')
        self.config.rename(destination)
        self.config.symlink_to(destination, target_is_directory=True)
        try:
            for args in (('--purge', '--dry-run'), ('--purge',)):
                result = self.run_uninstall(*args, rc=1)
                self.assertIn('purge path must not contain symlinks', result.stderr)
                self.assertEqual(self.calls(), '')
                self.assertTrue(self.UNIT.exists())
                self.assertTrue(self.DROPIN.exists())
                self.assertEqual((destination / 'brokers.yaml').read_bytes(),
                                 before[self.config / 'brokers.yaml'][0])
        finally:
            self.config.unlink()
            destination.rename(self.config)
        self.assertEqual(self.snapshot(self.data_paths()), before)

    def test_account_parser_rejects_unknown_incomplete_duplicate_and_symlink(self):
        self.run_install('--user', 'someoneelse', '--group', 'servicegroup')
        self.log.write_text('')
        original = self.DROPIN.read_text()
        for content in ('User=someoneelse\nGroup=servicegroup\n', '[Service]\nUser=someoneelse\n',
                        original + 'User=someoneelse\n', original + 'Environment=PRIVATE_MARKER\n'):
            self.DROPIN.write_text(content)
            result = self.run_uninstall('--remove-user', rc=1)
            self.assertNotIn('PRIVATE_MARKER', result.stderr)
            self.assertTrue(self.UNIT.exists())
            pwd.getpwnam('someoneelse')
            grp.getgrnam('servicegroup')
        self.DROPIN.unlink()
        self.DROPIN.symlink_to(self.config / 'rules.yaml')
        self.run_uninstall('--remove-user', rc=1)
        self.assertEqual(self.calls(), '')

    def test_unrelated_files_survive_combined_purge_and_account_removal(self):
        self.run_install('--user', 'someoneelse', '--group', 'servicegroup')
        self.seed_state()
        outside = self.base / 'operator-data'
        outside.write_text('unrelated operator data\n')
        os.chown(outside, pwd.getpwnam('someoneelse').pw_uid, grp.getgrnam('servicegroup').gr_gid)
        before = self.snapshot((outside,))
        extra = self.DROPIN_DIR / '20-operator.conf'
        extra.write_text('[Service]\nRestartSec=10\n')
        link = self.config / 'external'
        link.symlink_to(outside)
        result = self.run_uninstall('--purge', '--remove-user')
        self.assert_installer_paths_gone()
        self.assert_data_gone()
        self.assertFalse(os.path.lexists(link))
        self.assertFalse(extra.exists())
        self.assertEqual(self.snapshot((outside,)), before)
        self.assertIn(f'uninstall: will delete {link}', result.stdout)
        self.assertNotIn(f'uninstall: will delete {outside}', result.stdout)

    def test_nonroot_dry_run_only_prints_noninteractive_sudo(self):
        self.run_install('--user', 'someoneelse', '--group', 'servicegroup')
        self.seed_state()
        before = self.snapshot(self.data_paths())
        self.log.write_text('')
        result = subprocess.run(['runuser', '-u', 'nobody', '--', 'bash', str(self.uninstaller),
                                 '--config-dir', str(self.config), '--dry-run'],
                                env=self.env, text=True, capture_output=True, timeout=20)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('DRY-RUN: sudo -n -- systemctl stop', result.stdout)
        self.assertEqual(self.calls(), '')
        self.assertEqual(self.snapshot(self.data_paths()), before)

    def test_default_account_and_explicit_removal_flags(self):
        self.env.update(MQTTX_TEST_USER='mqttxchange', MQTTX_TEST_GROUP='mqttxchange')
        self.run_install()
        self.seed_state('mqttxchange', 'mqttxchange')
        self.run_uninstall('--purge', '--remove-user', '--user', 'mqttxchange', '--group', 'mqttxchange')
        self.assert_installer_paths_gone()
        self.assert_data_gone()
        for lookup in (pwd.getpwnam, grp.getgrnam):
            with self.assertRaises(KeyError):
                lookup('mqttxchange')

    def test_path_parity_and_destructive_safety_guards(self):
        for path, rc in (('/etc/mqttx.d', 1), ('/etc/a/../b', 1), ('/etc/a b', 1),
                         ('/etc/a/', 1), ('/tmp/config', 1), ('/run/config', 1),
                         ('/etc/mqttx-a_1', 0), ('/opt/mqttx/config', 0)):
            with self.subTest(path=path):
                self.run_install('--dry-run', '--config-dir', path, rc=rc)
                self.run_uninstall('--dry-run', '--config-dir', path, rc=rc)
        for args in (('--purge', '--config-dir', '/etc'), ('--remove-user', '--user', 'root'),
                     ('--remove-user', '--group', 'root')):
            for dry in ((), ('--dry-run',)):
                self.run_uninstall(*args, *dry, rc=1)

    def test_uninstall_rejects_bad_arguments(self):
        for args in (('--config-dir',), ('--unknown',), ('--config-dir', '/tmp/config'),
                     ('--config-dir', '/etc/a b'), ('--config-dir', '/etc/../etc/a'),
                     ('--user',), ('--group',),
                     ('--remove-user', '--user', '0'),
                     ('--remove-user', '--user', '-bad'),
                     ('--remove-user', '--group', 'a b')):
            with self.subTest(args=args):
                self.run_uninstall(*args, rc=1)
        self.assertEqual(self.calls(), '')


if __name__ == '__main__':
    if os.geteuid() != 0 or os.environ.get('MQTTX_PACKAGING_TEST_CONTAINER') != '1':
        raise SystemExit('refusing: requires root inside an explicitly disposable test container')
    unittest.main(verbosity=2)
