import importlib.util
import os
import pathlib
import select
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from contextlib import suppress
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('swe_watchdog', pathlib.Path(__file__).with_name('swe_watchdog.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)

class WatchdogTests(unittest.TestCase):
    def test_forward_wall_clock_jump_expires_even_when_monotonic_has_not(self):
        self.assertTrue(module.deadline_expired(100, 500, 30, wall_now=150, monotonic_now=501))
        self.assertTrue(module.deadline_expired(100, 500, 30, wall_now=80, monotonic_now=531))
        self.assertFalse(module.deadline_expired(100, 500, 30, wall_now=110, monotonic_now=510))

    def test_timeout_kills_the_child_process_group(self):
        with tempfile.TemporaryDirectory() as directory:
            marker = pathlib.Path(directory) / 'late-write'
            child = 'import time,pathlib; time.sleep(1); pathlib.Path(' + repr(str(marker)) + ').touch()'
            parent = 'import subprocess,sys,time; subprocess.Popen([sys.executable,"-c",' + repr(child) + ']); time.sleep(10)'
            process = subprocess.Popen([sys.executable, '-c', parent], start_new_session=True)
            status = module.wait_with_deadline(process, timeout=0.15, poll_interval=0.02, grace=0.1)
            self.assertEqual(status, 'timeout')
            self.assertIsNotNone(process.poll())
            time.sleep(1.2)
            self.assertFalse(marker.exists())

    def test_completed_command_is_not_marked_as_timeout(self):
        process = subprocess.Popen([sys.executable, '-c', 'pass'], start_new_session=True)
        self.assertEqual(module.wait_with_deadline(process, timeout=5), 'finished')
        self.assertEqual(process.returncode, 0)

    def test_completion_after_deadline_is_not_reported_as_finished(self):
        process = subprocess.Popen(
            [sys.executable, '-c', 'import time; time.sleep(0.1)'],
            start_new_session=True,
        )
        self.addCleanup(self.reap_process_group, process)
        started = time.monotonic()
        status = module.wait_with_deadline(process, timeout=0.05, poll_interval=0.5)
        elapsed = time.monotonic() - started
        self.assertEqual(status, 'timeout')
        self.assertLess(elapsed, 0.35)

    def start_process_with_descendant(self, *, keep_leader_alive):
        child = 'import time; print("ready", flush=True); time.sleep(10)'
        parent = (
            'import subprocess,sys,time; '
            f'subprocess.Popen([sys.executable, "-c", {child!r}])'
        )
        if keep_leader_alive:
            parent += '; time.sleep(10)'
        process = subprocess.Popen(
            [sys.executable, '-c', parent], start_new_session=True, stdout=subprocess.PIPE,
        )
        self.addCleanup(process.stdout.close)
        self.addCleanup(self.reap_process_group, process)
        return process

    def reap_process_group(self, process):
        with suppress(ProcessLookupError):
            os.killpg(process.pid, signal.SIGKILL)
        process.wait(timeout=5)

    def assert_descendant_stdout_closed(self, process):
        while True:
            readable, _, _ = select.select([process.stdout], [], [], 1)
            self.assertTrue(readable, 'a descendant still holds stdout open')
            if not os.read(process.stdout.fileno(), 4096):
                return

    def test_leader_exit_kills_surviving_descendant(self):
        process = self.start_process_with_descendant(keep_leader_alive=False)
        self.assertEqual(module.wait_with_deadline(process, timeout=5), 'finished')
        self.assertEqual(process.returncode, 0)
        self.assert_descendant_stdout_closed(process)

    def test_missing_leader_session_still_cleans_up_descendants(self):
        process = self.start_process_with_descendant(keep_leader_alive=False)
        readable, _, _ = select.select([process.stdout], [], [], 5)
        self.assertTrue(readable, 'descendant did not start')
        self.assertEqual(os.read(process.stdout.fileno(), 4096), b'ready\n')
        with patch.object(module.os, 'getsid', side_effect=ProcessLookupError):
            self.assertEqual(module.wait_with_deadline(process, timeout=5), 'finished')
        self.assertEqual(process.returncode, 0)
        self.assert_descendant_stdout_closed(process)

    def test_keyboard_interrupt_kills_process_group_and_reaps_leader(self):
        process = self.start_process_with_descendant(keep_leader_alive=True)
        readable, _, _ = select.select([process.stdout], [], [], 5)
        self.assertTrue(readable, 'descendant did not start')
        self.assertEqual(os.read(process.stdout.fileno(), 4096), b'ready\n')

        with patch.object(module, 'deadline_expired', side_effect=KeyboardInterrupt):
            with self.assertRaises(KeyboardInterrupt):
                module.wait_with_deadline(process, timeout=5)

        self.assert_descendant_stdout_closed(process)
        self.assertEqual(process.returncode, -signal.SIGKILL)

    def test_rejects_process_outside_an_owned_session(self):
        with subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(10)']) as process:
            try:
                with patch.object(module.os, 'killpg') as kill_group:
                    with self.assertRaisesRegex(ValueError, 'start_new_session'):
                        module.wait_with_deadline(process, timeout=5)
                    kill_group.assert_not_called()
            finally:
                process.terminate()

if __name__ == '__main__':
    unittest.main()

