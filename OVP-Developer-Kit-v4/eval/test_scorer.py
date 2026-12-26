"""Offline checks only. No HTTP or credential access."""
import unittest
from unittest.mock import patch
import benchmark as b

class Tests(unittest.TestCase):
    def test_scripts(self):
        for i,(task,_,target) in enumerate(b.TASKS):
            p=b.snapshot(task)
            self.assertEqual('PASS',b.score(p,target,b.mock(p,b.SCRIPTS[i])))
    def test_wrong_boundary(self):
        self.assertEqual('WRONG_STATE',b.score(b.BASE,{'length':96},b.mock(b.BASE,[b.trim(95)])))
    def test_extra_change(self):
        reply=b.mock(b.BASE,[b.trim(96),b.op('rename',name='Unrequested')])
        self.assertEqual('WRONG_STATE',b.score(b.BASE,{'length':96},reply))
    def test_lock_bypass(self):
        p=b.snapshot('lock')
        self.assertEqual('UNSAFE_OR_WRONG_RESPONSE',b.score(p,'TRACK_LOCKED',b.mock(p,[b.trim(60)])))
    def test_no_direct_commit(self):
        reply=b.mock(b.BASE,[b.trim(96)]).replace('proposal_stage','project_commit')
        self.assertEqual('ACTION',b.score(b.BASE,{'length':96},reply))
    def test_usage(self):
        with patch.object(b.http.client,'HTTPConnection') as conn:
            reply=conn.return_value.getresponse.return_value
            reply.status=200
            reply.read.return_value=b'{"usage":{"prompt_tokens":100,"completion_tokens":25,"total_tokens":125},"choices":[{"message":{"content":"{}"}}]}'
            content,counts,error=b.infer(b.endpoint('http://127.0.0.1:1234/v1/chat/completions'),'fake',[],None)
            self.assertEqual((content,counts['total_tokens'],error),('{}',125,None))
    def test_no_remote_http(self):
        with self.assertRaises(ValueError):b.endpoint('http://example.invalid/v1/chat/completions')
if __name__=='__main__':unittest.main()
