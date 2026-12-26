"""Read a project and optional transaction files. Output a new preview, never write to the originals."""
from reference import Project,read,Failure
import argparse,json,sys
a=argparse.ArgumentParser(description=__doc__)
a.add_argument('project')
a.add_argument('transactions',nargs='*')
a.add_argument('--receipts',action='store_true')
args=a.parse_args()
try:
    model=Project(read(args.project))
    receipts=[model.submit(read(p)) for p in args.transactions]
    print(json.dumps(receipts if args.receipts else model.p,indent=2,allow_nan=False,ensure_ascii=False))
except (Failure,ValueError,OSError) as e:
    print(json.dumps({'code':getattr(e,'code','INVALID_INPUT'),'message':str(e)[:1000],'retryable':False}),file=sys.stderr)
    sys.exit(2)
