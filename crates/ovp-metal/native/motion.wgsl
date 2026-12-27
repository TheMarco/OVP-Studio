// Straight RGBA16LE in linear light. Keep opcodes in sync with motion.rs.
struct Settings { w:u32, h:u32, mode:u32, n:u32, u:array<f32,32>, code:array<vec2f,64> }
@group(0) @binding(0) var<storage,read> src:array<vec2u>;
@group(0) @binding(1) var<storage,read> aux:array<vec2u>;
@group(0) @binding(2) var<storage,read_write> dst:array<vec2u>;
@group(0) @binding(3) var<storage,read> cfg:Settings;

fn rgba(v:vec2u)->vec4f { return vec4f(unpack2x16unorm(v.x),unpack2x16unorm(v.y)); }
fn luma(v:vec3f)->f32 { return dot(v,vec3f(0.2126,0.7152,0.0722)); }
fn indexOf(uv:vec2f)->u32 {
  let size=vec2f(f32(cfg.w),f32(cfg.h));
  let xy=vec2u(clamp(uv*size,vec2f(0),size-vec2f(1)));
  return xy.y*cfg.w+xy.x;
}
fn at(uv:vec2f)->vec4f { return rgba(src[indexOf(uv)]); }
fn noise(i:u32)->f32 {
  var n=i*747796405u+2891336453u;
  n=((n>>((n>>28u)+4u))^n)*277803737u;
  return f32((n>>22u)^n)/4294967296.0;
}
fn expression(p:vec4f,uv:vec2f)->vec4f {
  var stack:array<vec3f,16>;
  var n=0u;
  for(var i=0u;i<cfg.n;i++) {
    let inst=cfg.code[i];
    let op=u32(inst.x);
    let eat=select(select(3u,2u,op<=23u),select(1u,0u,op<=8u),op<=18u);
    if (n<eat || n-eat>=16u) {return p;}
    n-=eat;
    let a=stack[n]; let b=stack[min(n+1u,15u)]; let c=stack[min(n+2u,15u)];
    var v=vec3f(0);
    switch op {
      case 0u:{v=vec3f(inst.y);}
      case 1u:{v=p.rgb;}
      case 2u:{v=vec3f(uv.x);}
      case 3u:{v=vec3f(uv.y);}
      case 4u,5u,6u,7u,8u:{v=vec3f(cfg.u[op-4u]);}
      case 9u:{v=sin(a);}
      case 10u:{v=cos(a);}
      case 11u:{v=abs(a);}
      case 12u:{v=fract(a);}
      case 13u:{v=1.0-a;}
      case 14u:{v=vec3f(luma(a));}
      case 15u,16u,17u:{v=vec3f(a[op-15u]);}
      case 18u:{v=saturate(a);}
      case 19u:{v=a+b;}
      case 20u:{v=a-b;}
      case 21u:{v=a*b;}
      case 22u:{v=min(a,b);}
      case 23u:{v=max(a,b);}
      case 24u:{v=vec3f(a.x,b.x,c.x);}
      default:{v=mix(a,b,c);}
    }
    stack[n]=clamp(v,vec3f(-10000),vec3f(10000));
    n++;
  }
  return vec4f(mix(p.rgb,stack[0],cfg.u[5]),p.a);
}
@compute @workgroup_size(8,8,1)
fn main(@builtin(global_invocation_id) id:vec3u) {
  if(id.x>=cfg.w || id.y>=cfg.h){return;}
  let i=id.x+id.y*cfg.w;
  let size=vec2f(f32(cfg.w),f32(cfg.h));
  let uv=(vec2f(id.xy)+0.5)/size;
  let x=uv.x; let y=uv.y;
  let p=rgba(src[i]);
  let u=cfg.u;
  var q=p;
  switch cfg.mode {
    case 1u:{
      let b=rgba(aux[i]); let a=b.a*u[1]; let s=b.rgb; let d=p.rgb;
      var v=s;
      switch u32(u[0]) {
        case 1u:{v=s+d-s*d;}
        case 2u:{v=min(s+d,vec3f(1));}
        case 3u:{v=max(s,d);}
        case 4u:{v=abs(s-d);}
        case 5u:{v=s*d;}
        case 6u:{v=select(1.0-2.0*(1.0-d)*(1.0-s),2.0*d*s,d<vec3f(0.5));}
        default:{}
      }
      let alpha=p.a+a*(1.0-p.a);
      q=vec4f((p.a*d*(1.0-a)+a*mix(s,v,p.a))/max(alpha,1e-7),alpha);
      if(u[0]==7.0){q=mix(p,b,u[1]);}
    }
    case 2u:{
      let delta=abs(uv-vec2f(u[1],u[2]))*2.0/vec2f(u[3],u[4]);
      var m=saturate((1.0-select(length(delta),max(delta.x,delta.y),u[0]==1.0))/max(u[5],0.00001));
      if(u[0]==2.0){m=luma(rgba(aux[i]).rgb);}
      if(u[0]==3.0){m=rgba(aux[i]).a;}
      q.a*=select(m,1.0-m,u[6]>0.0);
    }
    case 3u:{
      var blur=vec3f(0); var glow=vec3f(0); var glints=vec3f(0);
      if(u[0]+u[1]+u[6]+u[7]+u[8]>0.0){
        for(var j=-2;j<=2;j++){for(var k=-2;k<=2;k++){
          let v=at(uv+vec2f(f32(j),f32(k))*(0.004*size.y)/size);
          let bright=max(0.0,luma(v.rgb)-u[2])*v.a;
          blur+=v.rgb*0.04; glow+=v.rgb*bright*0.04;
          if(j==0 || k==0){glints+=v.rgb*bright/9.0;}
        }}
      }
      let d=dot(uv-0.5,uv-0.5);
      let grain=u[3]*(noise(i+u32(u[12]))-0.5)*0.25;
      let scan=select(1.0,1.0-u[11]*0.7,id.y%2u==1u);
      let ch=vec3f(at(uv+vec2f(u[5],0)).r,p.g,at(uv-vec2f(u[5],0)).b);
      let base=mix(ch,blur,u[8])+(ch-blur)*u[7];
      let light=glow*(u[0]+u[1]*vec3f(1,0.24,0.04))+u[6]*glints;
      let v=saturate((base+light+grain)*scan*(1.0-u[4]*d*2.0));
      q=vec4f(mix(mix(v,1.0-v,u[10]),vec3f(1),u[9]),p.a);
    }
    case 4u:{
      let center=vec2f(u[0],u[1]); var delta=uv-center;
      let r=length(delta);
      if(u[7]>=2.0 && r>0.0){
        let period=6.28318530718/u[7];
        let angle=abs(fract(atan2(delta.y,delta.x)/period+0.5)-0.5)*period;
        delta=vec2f(cos(angle),sin(angle))*r;
      }
      let factor=(1.0+u[4]*0.18*exp(-350.0*(r-u[5])*(r-u[5])))/u[2];
      var pos=center+delta*factor+vec2f(u[8]+(noise(id.y/8u+u32(u[10]))-0.5)*u[3]*0.24,u[9]);
      if(u[6]==1.0){pos.x=1.0-pos.x;}
      if(u[6]==2.0){pos.y=1.0-pos.y;}
      if(u[6]==3.0){pos.x=0.5+abs(pos.x-0.5);}
      q=at(pos);
    }
    case 5u:{
      let z=luma(rgba(aux[i]).rgb);
      let d=abs(z-u[1]);
      if(u[0]==0.0){
        var sum=vec3f(0);
        for(var j=-2;j<=2;j++){for(var k=-2;k<=2;k++){
          sum+=at(uv+vec2f(f32(k),f32(j))*d*u[2]*0.009*size.y/size).rgb*0.04;
        }}
        q=vec4f(sum,p.a);
      }else{
        let prev=luma(rgba(aux[i-min(id.x,1u)]).rgb);
        var s=0.0;
        switch u32(u[0]){
          case 1u:{s=1.0-z;}
          case 2u:{s=saturate(abs(prev-z)*24.0);}
          case 3u:{s=z*0.65+(prev-z)*4.0;}
          case 4u:{s=saturate(1.0-abs(z-fract(u[8]))*22.0);}
          default:{
            for(var j=0;j<12;j++){
              s+=(1.0-luma(rgba(aux[indexOf(mix(uv,vec2f(u[6],u[7]),f32(j)/12.0))]).rgb))/12.0;
            }
            s*=1.0-z;
          }
        }
        let color=vec3f(u[3],u[4],u[5]);
        let v=select(p.rgb+s*u[2]*color,mix(p.rgb,color,s*u[2]),u[0]==1.0);
        q=vec4f(v,p.a);
      }
    }
    case 6u:{
      let den=u[6]*x+u[7]*y+u[8];
      let pos=vec2f(u[0]*x+u[1]*y+u[2],u[3]*x+u[4]*y+u[5])/den;
      q=vec4f(0);
      if(all(pos>=vec2f(0)) && all(pos<vec2f(1))){q=at(pos);}
    }
    case 7u:{
      let t=u[1]; let k=u[2]; let d=length(uv-0.5);
      var a=0.0;
      switch u32(u[0]){
        case 1u:{a=select(0.0,1.0,min(fract(x*k),fract(y*k+t*0.1))<0.055);}
        case 2u:{a=0.5+0.25*(sin(x*k+t)+cos(y*k-t+d*k));}
        case 3u:{a=0.5+0.5*cos(k*log(max(d,0.001))+t);}
        default:{}
      }
      q=mix(vec4f(u[3],u[4],u[5],u[6]),vec4f(u[7],u[8],u[9],u[10]),a);
    }
    default:{q=expression(p,uv);}
  }
  dst[i]=vec2u(pack2x16unorm(q.rg),pack2x16unorm(q.ba));
}
