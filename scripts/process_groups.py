"""Join only the processes started by a Linux test or proof command."""
import ctypes
import os
import signal


def adopt_children():
    # PID 1 in a build container need not reap orphaned grandchildren.
    PR_SET_CHILD_SUBREAPER = 36
    if ctypes.CDLL(None, use_errno=True).prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0):
        raise OSError(ctypes.get_errno(), "cannot adopt command descendants")


def kill_group(process):
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass


def reap_group(process):
    # The command itself has been joined. Only wait for its process group.
    try:
        while True:
            pid, _ = os.waitpid(-process.pid, os.WNOHANG)
            if pid == 0:
                kill_group(process)
                os.waitpid(-process.pid, 0)
    except ChildProcessError:
        pass
