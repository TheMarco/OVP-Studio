"""A complete offline v4 review loop with SQLite close/reopen, rebase, and selective reversal."""
from workflow import Workspace, compile_intent
from reference import ROOT, read
from tempfile import TemporaryDirectory
from pathlib import Path
import json


def exercise():
    with TemporaryDirectory() as tmp:
        file = Path(tmp) / 'journal.sqlite'
        p = read(ROOT / 'fixture/project.json')
        w = Workspace(file, p)
        x = compile_intent(p, 'opening96', dict(
            kind='trim.linked', sequenceId='main', clipId='opening', edge='tail', toFrame=96,
        ))
        w.stage('first', 'assistant', 'assembly', x['transaction'])
        w.close()
        w = Workspace(file)
        pending = w.get('first')
        a = w.decide('first', w.review('first'), 'accept', 'Use the shorter opening')
        w.stage('light', 'assistant', 'look', read(ROOT / 'examples/grade.json'))
        old = w.review('light')
        human = w.direct(read(ROOT / 'fixture/extend.json'))
        current = w.review('light')
        b = w.decide('light', current, 'accept', 'Checked the longer shot')
        assert current['reviewDigest'] != old['reviewDigest'] and b['receipt']['rebasedFrom'] == 1
        rc = w.revert('look', 3, apply=True)
        w.close()
        w = Workspace(file)
        shot = w.snapshot()['sequences']['main']['clips']['opening']
        assert shot['length'] == 120 and not shot['effects']
        w.close()
        return dict(
            change=x['changes'], afterRestart=pending, firstApproval=a, laterEdit=human,
            oldReview=old, newReview=current, secondApproval=b, revert=rc, finalShot=shot,
        )


if __name__ == '__main__':
    print(json.dumps(exercise(), indent=2))
