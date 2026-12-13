"""Bound a local benchmark process group by wall and monotonic deadlines."""
import os
import signal
import time


def deadline_expired(start_wall, start_monotonic, timeout, *, wall_now=None, monotonic_now=None):
    wall_now = time.time() if wall_now is None else wall_now
    monotonic_now = time.monotonic() if monotonic_now is None else monotonic_now
    return wall_now - start_wall >= timeout or monotonic_now - start_monotonic >= timeout


def _signal_group(group_id, sig):
    try:
        os.killpg(group_id, sig)
    except ProcessLookupError:
        pass


def wait_with_deadline(process, timeout, poll_interval=0.2, grace=2):
    """Wait for an unreaped process started with start_new_session=True."""
    if timeout <= 0 or poll_interval <= 0 or grace < 0:
        raise ValueError('timeout and poll_interval must be positive; grace must be nonnegative')
    group_id = process.pid
    try:
        session_id = os.getsid(group_id)
    except ProcessLookupError:
        session_id = None
    if session_id is not None and session_id != group_id:
        raise ValueError('process must be started with start_new_session=True')
    try:
        start_wall, start_monotonic = time.time(), time.monotonic()
        while True:
            if deadline_expired(start_wall, start_monotonic, timeout):
                return 'timeout'
            if process.poll() is not None:
                return (
                    'timeout' if deadline_expired(start_wall, start_monotonic, timeout)
                    else 'finished'
                )
            remaining = min(
                timeout - (time.time() - start_wall),
                timeout - (time.monotonic() - start_monotonic),
            )
            time.sleep(max(0, min(poll_interval, remaining)))
    finally:
        _signal_group(group_id, signal.SIGKILL)
        process.wait()
