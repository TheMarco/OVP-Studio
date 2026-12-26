"""Drive the real fixture via both command states and MLT. No input outside this pack."""
import sys,tempfile
from hashlib import sha256
from reference import *
sys.path.insert(0,str(ROOT/'fixture'))
from check_mlt import render
from check_frames import verify,MEDIA,RATE,run

def exercise():
    p=Project(read(ROOT/'fixture/project.json'))
    require(sha256(MEDIA.read_bytes()).hexdigest()==p.p['assets']['roll']['sha256'],'HASH_MISMATCH')
    samples=[]
    for rev,path in enumerate([None,'trim.json','extend.json']):
        receipt=None
        if path:
            t=read(ROOT/'fixture'/path)
            receipt=p.submit(t,'agent' if rev==1 else 'human')
        s=p.p['sequences']['main'];c=s['clips']['opening'];a=p.p['assets'][c['source']['assetId']]
        require(rat(s['fps'])==RATE==rat(a['streams']['picture']['nominalFps']) and rat(c['speed'])==1,'PROFILE')
        first=math.floor(rat(c['sourceIn'])*RATE)
        with tempfile.TemporaryDirectory() as tmp:
            movie=Path(tmp)/'render.mov'
            render(movie,first,c['length'],'rgb')
            result=verify(movie,[144,96,120][rev])
            samples.append({'revision':p.p['revision'],'receipt':receipt,**result})
    stale=read(ROOT/'examples/grade.json')
    try:p.submit(stale,actor='agent')
    except Failure as exc:
        require(exc.code=='REVISION_CONFLICT','WRONG_ERROR')
    else:raise RuntimeError('stale edit was accepted')
    require(p.p['revision']==2,'MUTATED')
    stale.update(baseRevision=2,transactionId='reviewMarker',description='Mark reviewed portion',
       operations=[dict(op='marker.put',sequenceId='main',markerId='check',marker=dict(label='Reviewed',kind='note',frame=0,length=96))])
    recovered=p.submit(stale,actor='agent')
    return {'mlt':run(['melt','-version']).decode().splitlines()[0],'renders':samples,
            'staleEdit':'REVISION_CONFLICT','revisedProposal':recovered,'status':'PASS'}
if __name__=='__main__':print(json.dumps(exercise(),indent=2))
