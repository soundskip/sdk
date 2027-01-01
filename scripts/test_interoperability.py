import contextlib
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import unittest

from interoperability import Failure, Harness


class HarnessTests(unittest.TestCase):
    def setUp(self):
        self.stack = contextlib.ExitStack()
        self.addCleanup(self.stack.close)
        root = Path(self.stack.enter_context(tempfile.TemporaryDirectory()))
        self.h = Harness(root, self.stack)

    def writer(self, exit_status=0):
        lock = self.h.root / ".soundskip-publish.lock"
        process = subprocess.Popen(
            [sys.executable, "-c", """
from pathlib import Path
import signal
import sys
import threading

lock = Path(sys.argv[1])
def terminate(_signal, _frame):
    lock.rmdir()
    raise SystemExit(int(sys.argv[2]))
signal.signal(signal.SIGTERM, terminate)
lock.mkdir()
print("ready", flush=True)
threading.Event().wait(30)
""", str(lock), str(exit_status)],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=self.h.env,
        )
        self.stack.callback(process.stdout.close)
        self.stack.callback(self.h.stop, process)
        ready, _, _ = select.select([process.stdout], [], [], 5)
        self.assertTrue(ready, "test writer did not become ready")
        self.assertEqual(process.stdout.readline(), b"ready\n")
        return process, lock

    def test_quiesce_releases_exclusive_source_lock_before_capture(self):
        writer, lock = self.writer()
        with self.assertRaises(FileExistsError):
            lock.mkdir()
        self.h.quiesce(writer, label="initial snapshot")
        lock.mkdir()
        self.assertEqual(writer.returncode, 0)
        lock.rmdir()

    def test_quiesce_rejects_abnormal_writer_shutdown(self):
        writer, _ = self.writer(exit_status=7)
        with self.assertRaisesRegex(Failure, "restore snapshot: writer exit status 7"):
            self.h.quiesce(writer, label="restore snapshot")

    def test_quiesce_rejects_writer_that_already_exited(self):
        writer = self.h.start([sys.executable, "-c", "pass"])
        writer.wait(timeout=5)
        with self.assertRaisesRegex(Failure, "hide snapshot: writer exited before capture"):
            self.h.quiesce(writer, label="hide snapshot")

    def test_failed_command_reports_step_and_status_without_secrets(self):
        secret = "private-test-credential"
        with self.assertRaises(Failure) as failure:
            self.h.run(
                [sys.executable, "-c",
                 "import os, sys; print(sys.argv[1]); print(os.environ['PRIVATE_TEST'], file=sys.stderr); sys.exit(23)",
                 secret],
                env={"PRIVATE_TEST": secret}, label="initial snapshot",
            )
        self.assertEqual(str(failure.exception), "initial snapshot: exit status 23 (expected zero)")

    def test_unexpected_success_reports_nonzero_expectation(self):
        with self.assertRaises(Failure) as failure:
            self.h.run([sys.executable, "-c", "pass"], ok=False, label="invalid document")
        self.assertEqual(str(failure.exception), "invalid document: exit status 0 (expected nonzero)")

    def test_expected_failure_still_rejects_partial_output(self):
        with self.assertRaises(Failure) as failure:
            self.h.run(
                [sys.executable, "-c", "import sys; print('private-test-output'); sys.exit(1)"],
                ok=False, label="invalid document",
            )
        self.assertEqual(str(failure.exception), "invalid document: failure leaked partial output")

    def test_timeout_reports_step_without_command_or_output(self):
        with self.assertRaises(Failure) as failure:
            self.h.run(
                [sys.executable, "-c", "import threading; threading.Event().wait(30)", "private-test-argument"],
                label="mirror update", timeout=0.1,
            )
        self.assertEqual(str(failure.exception), "mirror update: timed out after 0.1s")

    def test_start_failure_reports_step_without_path(self):
        with self.assertRaises(Failure) as failure:
            self.h.run([self.h.root / "private-test-path"], label="build CLI")
        self.assertEqual(str(failure.exception), "build CLI: could not start command")

    def test_invalid_json_reports_step_without_output(self):
        with self.assertRaises(Failure) as failure:
            self.h.json([sys.executable, "-c", "print('private-test-output')"], label="retrieve")
        self.assertEqual(str(failure.exception), "retrieve: invalid JSON output")


if __name__ == "__main__":
    unittest.main()
