"""Portable presentation index v1. PTS ticks are before normalization."""
from bisect import bisect_right
from reference import shape, rat, require, digest

def lookup(index, expected, asset_hash, stream_id, source_seconds):
    shape('index',index)
    require(digest(index)==expected and index['assetHash']==asset_hash and index['streamId']==stream_id,'HASH_MISMATCH')
    pts=index['pts'];t=rat(index['timeBase'])
    require(all(a<b for a,b in zip(pts,pts[1:])) and pts[-1]<index['endExclusive'],'MISSING_INDEX')
    tick=index['origin']+source_seconds/t
    require(pts[0]<=tick<index['endExclusive'],'SOURCE_OUT_OF_RANGE')
    return bisect_right(pts,tick)-1
