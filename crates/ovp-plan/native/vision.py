"""OVP's isolated pixel-in, measurements-out helper. No paths from the project."""
import hashlib
import json
from pathlib import Path
import sys

import cv2
import numpy as np

cv2.setNumThreads(2)
args = json.loads(sys.stdin.buffer.readline())
action = args["action"]
w, h = args["width"], args["height"]
size = np.array([w,h],np.float32)
previous = None
tracked = None
if action in ("segment","depth"):
    import onnxruntime as ort
    segmentation = action == "segment"
    filename, digest = (
        ("u2net_human_seg.onnx","01eb6a29a5c4d8edb30b56adad9bb3a2a0535338e480724a213e0acfd2d1c73c")
        if segmentation else
        ("depth.onnx","afb6a5c28f3b6bf1618c6e43f02073ef9dfdc70e937502d51603e57b0a1df10c"))
    weights = (Path(sys.prefix)/filename).read_bytes()
    if hashlib.sha256(weights).hexdigest() != digest:
        raise ValueError("Reinstall the local vision models")
    opts = ort.SessionOptions()
    opts.intra_op_num_threads = 4
    net = ort.InferenceSession(weights,opts,providers=["CPUExecutionProvider"])
    del weights
    baseline = None
    filtered = None
elif action == "track":
    tracked = np.array(args["points"],np.float32).reshape(-1,2)*size
else:
    detector = cv2.CascadeClassifier(cv2.data.haarcascades+"haarcascade_frontalface_default.xml")

def infer(rgb):
    global baseline,filtered
    shape=(320,320) if segmentation else tuple((np.maximum(1,np.round(size/max(size)*37))*14).astype(int))
    image = cv2.resize(rgb,shape,interpolation=cv2.INTER_AREA).astype(np.float32)
    image = image/(max(float(image.max()),1) if segmentation else 255)
    image = (image-[0.485,0.456,0.406])/[0.229,0.224,0.225]
    tensor = image.transpose(2,0,1)[None].astype(np.float32)
    out = net.run([net.get_outputs()[0].name],{net.get_inputs()[0].name:tensor})[0].squeeze()
    limits = np.percentile(out, [0,100] if segmentation else [2,98])
    if segmentation or baseline is None:
        baseline = limits
    else:
        baseline = baseline*0.9+limits*0.1
    field = np.clip((out-baseline[0])/max(baseline[1]-baseline[0],1e-5),0,1)
    field = cv2.resize(field,(192,108),interpolation=cv2.INTER_AREA)
    filtered = field if segmentation or filtered is None else filtered*0.25+field*0.75
    return cv2.imencode(".png",np.uint8(filtered*255+0.5))[1].tobytes().hex()

def follow(old,new,quad):
    mask=np.zeros_like(old)
    cv2.fillPoly(mask,[quad.astype(np.int32)],255)
    mask=cv2.dilate(mask,np.ones((13,13),np.uint8))
    pts=cv2.goodFeaturesToTrack(old,180,0.015,5,mask=mask)
    if pts is None or len(pts)<4:
        return None
    nxt,ok,_=cv2.calcOpticalFlowPyrLK(old,new,pts,None)
    back,valid,_=cv2.calcOpticalFlowPyrLK(new,old,nxt,None)
    good=(ok[:,0]>0)&(valid[:,0]>0)&(np.linalg.norm(pts-back,axis=2)[:,0]<1.5)
    if good.sum()<4:
        return None
    H,inliers=cv2.findHomography(pts[good],nxt[good],cv2.RANSAC,2.5)
    if H is None or inliers.sum()<4:
        return None
    moved=cv2.perspectiveTransform(quad[None],H)[0]
    ratio=cv2.contourArea(moved)/max(1.,cv2.contourArea(quad))
    if not np.isfinite(moved).all() or (cv2.isContourConvex(quad) and not cv2.isContourConvex(moved)) or not 0.5<ratio<2:
        return None
    return moved

while True:
    raw = sys.stdin.buffer.read(w*h*4)
    if not raw:
        break
    rgb=np.frombuffer(raw,np.uint8).reshape(h,w,4)[:,:,:3]
    gray=cv2.cvtColor(rgb,cv2.COLOR_RGB2GRAY)
    if action in ("depth","segment"):
        result=infer(rgb)
    elif action=="track":
        q=tracked if previous is None else follow(previous,gray,tracked)
        if q is not None:
            tracked=q
        result=(q/size).tolist() if q is not None else None
    else:
        boxes=detector.detectMultiScale(cv2.equalizeHist(gray),1.1,5,minSize=(24,24))
        result=[[x/w,y/h,(x+a)/w,(y+b)/h] for x,y,a,b in sorted(boxes,key=lambda b:-b[2]*b[3])]
    previous=gray
    print(json.dumps(result,allow_nan=False),flush=True)
