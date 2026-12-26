"""Record V4 reference calls while running the kit in place without editing it."""
import itertools
import json
import sys
import unittest
from pathlib import Path

kit = Path(__file__).resolve().parents[3] / "OVP-Developer-Kit-v4"
sys.path[:0] = [str(kit / "tools"), str(kit / "tests")]
import reference
import conformance
import operations


def emit(**fields):
    print(json.dumps(fields, separators=(",", ":")))


class TracedProject(reference.Project):
    serials = itertools.count()

    def __init__(self, p, branch="main"):
        super().__init__(p, branch)
        self.serial = next(self.serials)
        emit(model=self.serial, initial=p, branch=branch)

    def submit(self, tx, actor="human", dry=False, next_rev=None):
        case = dict(model=self.serial, tx=tx, actor=actor, dry=dry, revision=next_rev)
        try:
            result = super().submit(tx, actor, dry, next_rev)
        except reference.Failure as e:
            emit(**case, error=e.code)
            raise
        emit(**case, receipt=result)
        return result

    def restore(self, expected):
        super().restore(expected)
        emit(model=self.serial, restore=expected, digest=reference.digest(self.p))


suite = unittest.TestSuite()
for module in (conformance, operations):
    module.Project = TracedProject
    suite.addTests(unittest.defaultTestLoader.loadTestsFromModule(module))
report = unittest.TextTestRunner().run(suite)
if not report.wasSuccessful() or report.testsRun != 36 or report.skipped:
    sys.exit(1)
