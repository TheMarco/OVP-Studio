import {describe,it,expect} from 'vitest';
import {deliveryDestinations,queueKey,restoreQueue} from './deliveryQueue';
describe('saved deliveries',()=>{
  const job={path:'/cut.mov',preset:'master-sdr',sequenceId:'main',revision:8,branch:'portrait',range:[1,40],state:'running'};
  it('keeps identity and range, never silently reruns an interrupted job',()=>{
    const saved=restoreQueue(JSON.stringify([job,{...job,path:'/b.mov',state:'queued'},{...job,path:'/c.mov',state:'verified'}]));
    expect(saved.map(j=>j.state)).toEqual(['failed','queued','verified']);
    expect(saved[0]).toMatchObject({...job,state:'failed',restored:true});
    expect(queueKey('test','a')).not.toEqual(queueKey('test','b'));
    expect(queueKey('test','a')).not.toEqual(queueKey('new','a'));
  });
  it('keeps a direct master away from queued destinations, including Windows aliases',()=>{
    const reserve=deliveryDestinations(restoreQueue(JSON.stringify([{...job,state:'queued',path:'D:\\Cuts\\Master.mov'}])));
    expect(()=>reserve('d:/cuts/master.mov')).toThrow(/Another delivery/);
    expect(()=>reserve('d:/cuts/new.mov')).not.toThrow();
  });
  it('reserves each new path immediately across restored save prompts',()=>{
    const reserve=deliveryDestinations(restoreQueue(JSON.stringify([job,{...job,path:'/second.mov'}])));
    reserve('/out/new.mov','/cut.mov');
    expect(()=>reserve('/out/./new.mov','/second.mov')).toThrow(/Another delivery/);
    expect(()=>reserve('/cut.mov','/second.mov')).not.toThrow();
  });
  it('restores mixed queues without applying movie marks to stems',()=>{
    const stem={...job,range:undefined,path:'/music.wav',state:'queued',audio:{kind:'bus',id:'music',label:'Music'}};
    const saved=restoreQueue(JSON.stringify([job,stem]));
    expect(saved[1]).toMatchObject({audio:stem.audio,revision:8,state:'queued'});
    expect(()=>restoreQueue(JSON.stringify([{...stem,range:[1,8]}]))).toThrow();
  });
  it('rejects ambiguous, malformed and unpinned jobs',()=>{
    for(const bad of [[job,job],[{...job,revision:null}],[{...job,range:[9,9]}],{}])
      expect(()=>restoreQueue(JSON.stringify(bad))).toThrow();
  });
});
