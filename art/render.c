// Earshot artwork: original earbuds, case and headphones, drawn from distance fields.
// gcc -O3 -march=native -ffast-math -fopenmp render.c -o render -lm
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
typedef struct{float x,y,z;} V;
static inline V v(float x,float y,float z){return (V){x,y,z};}
static inline V add(V a,V b){return v(a.x+b.x,a.y+b.y,a.z+b.z);}
static inline V sub(V a,V b){return v(a.x-b.x,a.y-b.y,a.z-b.z);}
static inline V mul(V a,float s){return v(a.x*s,a.y*s,a.z*s);}
static inline V had(V a,V b){return v(a.x*b.x,a.y*b.y,a.z*b.z);}
static inline float dot(V a,V b){return a.x*b.x+a.y*b.y+a.z*b.z;}
static inline float len(V a){return sqrtf(dot(a,a));}
static inline V nrm(V a){return mul(a,1.f/(len(a)+1e-9f));}
static inline V crs(V a,V b){return v(a.y*b.z-a.z*b.y,a.z*b.x-a.x*b.z,a.x*b.y-a.y*b.x);}
static inline float cl(float x,float a,float b){return x<a?a:x>b?b:x;}
static inline float mixf(float a,float b,float t){return a+(b-a)*t;}
static inline V mixv(V a,V b,float t){return add(mul(a,1-t),mul(b,t));}
static inline float sst(float a,float b,float x){x=cl((x-a)/(b-a),0,1);return x*x*(3-2*x);}
static inline float smin(float a,float b,float k){float h=fmaxf(k-fabsf(a-b),0)/k;return fminf(a,b)-h*h*h*k/6;}
static inline float smax(float a,float b,float k){return -smin(-a,-b,k);}
static inline V rx(V p,float a){float c=cosf(a),s=sinf(a);return v(p.x,c*p.y-s*p.z,s*p.y+c*p.z);}
static inline V ry(V p,float a){float c=cosf(a),s=sinf(a);return v(c*p.x+s*p.z,p.y,-s*p.x+c*p.z);}
static inline V rz(V p,float a){float c=cosf(a),s=sinf(a);return v(c*p.x-s*p.y,s*p.x+c*p.y,p.z);}
static float ell(V p,V r){V a=v(p.x/r.x,p.y/r.y,p.z/r.z),b=v(a.x/r.x,a.y/r.y,a.z/r.z);float k0=len(a),k1=len(b);return k0*(k0-1)/(k1+1e-6f);}
static float pill(V p,float a,float R,float h,float r){
  float px=p.x-cl(p.x,-a,a);float d2=sqrtf(px*px+p.z*p.z)-R;
  float qx=d2+r,qy=fabsf(p.y)-h+r;
  return fminf(fmaxf(qx,qy),0)+sqrtf(fmaxf(qx,0)*fmaxf(qx,0)+fmaxf(qy,0)*fmaxf(qy,0))-r;}
static float tor(V p,float R,float r){float q=sqrtf(p.x*p.x+p.y*p.y)-R;return sqrtf(q*q+p.z*p.z)-r;}
static float cyl(V p,float R,float h,float r){float qx=sqrtf(p.x*p.x+p.y*p.y)-R+r,qy=fabsf(p.z)-h+r;
  return fminf(fmaxf(qx,qy),0)+sqrtf(fmaxf(qx,0)*fmaxf(qx,0)+fmaxf(qy,0)*fmaxf(qy,0))-r;}

enum{M_WHITE=1,M_METAL,M_TIP,M_WELL,M_LED,M_DARK,M_CUSH,M_LIDIN};
static int MODE=0; static float LID=0,RISE=0,FLOATT=0; static float GROUND=-1.25f;
typedef struct{float d;int m;} H;
static inline H hm(H a,float d,int m){if(d<a.d){a.d=d;a.m=m;}return a;}

// one bud, outer face toward +z, nozzle toward -z
static H bud(V p,float s){
  H h={1e9f,0};
  V q=p;
  float body=ell(q,v(0.98f,0.86f,0.50f));
  float back=ell(sub(q,v(-0.12f,-0.08f,-0.42f)),v(0.70f,0.64f,0.52f));
  body=smin(body,back,0.45f);
  // concave touch dish on the outer face
  float dish=ell(sub(q,v(0,0,1.22f)),v(0.95f,0.82f,0.80f));
  body=smax(body,-dish,0.10f);
  // nozzle
  V n=sub(q,v(-0.26f,0.06f,-0.86f)); n=ry(n,-0.35f);
  float noz=cyl(n,0.27f,0.34f,0.08f); body=smin(body,noz,0.28f);
  h=hm(h,body,M_WHITE);
  // ring around the dish
  V e=v(q.x/0.98f*0.92f,q.y/0.86f*0.92f,q.z-0.335f);
  h=hm(h,tor(e,0.655f,0.030f)*0.9f,M_METAL);
  // silicone tip
  V t=sub(n,v(0,0,-0.34f));
  float tip=ell(t,v(0.50f,0.50f,0.36f)); tip=smax(tip,-cyl(sub(t,v(0,0,-0.35f)),0.15f,0.25f,0.03f),0.05f);
  h=hm(h,tip,M_TIP);
  (void)s; return h;}

static H scene_case(V p){
  H h={1e9f,0};
  float out=pill(p,1.55f,1.72f,1.25f,0.98f);
  float cut=0.28f;
  if(1){
    float b=smax(out,p.y-(cut-0.018f),0.07f);
    V wl=p; wl.x=fabsf(p.x)-1.30f;
    float well=ell(sub(wl,v(0,cut+0.10f,0.02f)),v(1.12f,0.86f,1.10f));
    float inner=smax(b,-well,0.08f);
    int m=(b< -0.03f)?M_WELL:M_WHITE;
    h=hm(h,inner,m);
    V l=sub(p,v(0,-0.22f,1.715f)); float led=len(v(l.x,l.y,l.z*1.6f))-0.052f; h=hm(h,led*0.6f,M_LED);
  }
  { // lid, hinged at the back
    V piv=v(0,cut,-1.50f);
    V q=add(rx(sub(p,piv),LID),piv);
    float o=pill(q,1.55f,1.72f,1.25f,0.98f);
    float l=smax(o,(cut+0.018f)-q.y,0.07f);
    float cav=pill(sub(q,v(0,-0.05f,0)),1.55f,1.50f,1.10f,0.85f);
    float r=smax(l,-cav,0.07f);
    h=hm(h,r,(l< -0.06f)?M_LIDIN:M_WHITE);
  }
  if(RISE>0.001f) for(int i=0;i<2;i++){
    float s=i?1.f:-1.f; float e=RISE;
    float bob=0.05f*sinf(FLOATT*6.2831853f+i*0.9f)*sst(0.8f,1,e);
    V c=v(s*mixf(1.30f,1.52f,e),mixf(0.10f,2.72f,e)+bob,mixf(0.02f,0.95f,e));
    V q=sub(p,c); if(len(q)>1.9f){h=hm(h,len(q)-1.6f,M_WHITE);continue;}
    q.x*=s; // mirror
    q=ry(q,mixf(0.0f,-0.62f,e)); q=rx(q,mixf(1.45f,0.12f,e)); q=rz(q,mixf(0,0.22f,e));
    H b=bud(q,s); h=hm(h,b.d*0.85f,b.m);
  }
  return h;}

static H scene_head(V p){
  H h={1e9f,0}; p=ry(p,-0.52f);
  V q=sub(p,v(0,0.55f,0));
  // band: flattened arc, rises above the cups
  float a=q.y<-0.15f?fabsf(-0.15f-q.y):0; 
  V b=v(q.x,q.y<-0.15f?-0.15f:q.y,q.z);
  V bb=v(b.x,(b.y+0.15f)*0.93f,b.z*0.42f);
  float rr=sqrtf(bb.x*bb.x+bb.y*bb.y)-2.05f; 
  float band=sqrtf(rr*rr+bb.z*bb.z)-0.135f; band=sqrtf(fmaxf(band,0)*fmaxf(band,0)+a*a)+fminf(band,0);
  h=hm(h,band*0.8f,M_WHITE);
  float pad=rr+0.14f; float ang=atan2f(bb.x,bb.y); 
  float pd=sqrtf(pad*pad+bb.z*bb.z)-0.13f; pd=smax(pd,(fabsf(ang)-0.95f)*1.8f,0.12f); h=hm(h,pd*0.8f,M_CUSH);
  for(int i=0;i<2;i++){ float s=i?1.f:-1.f; V c=sub(p,v(s*2.02f,-1.10f,0)); c.x*=s;
    c=rz(c,0.07f);
    // slider rod
    V rd=sub(c,v(0.05f,1.02f,0)); float rod=sqrtf(rd.x*rd.x+rd.z*rd.z*0.35f)-0.085f; rod=smax(rod,fabsf(rd.y)-0.42f,0.05f); h=hm(h,rod,M_METAL);
    V k=v(c.z,c.y*0.84f,c.x);
    float cup=cyl(sub(k,v(0,0,0.16f)),0.98f,0.30f,0.26f); 
    float dish=ell(sub(k,v(0,0,1.16f)),v(1.0f,1.0f,0.78f)); cup=smax(cup,-dish,0.08f);
    h=hm(h,cup*0.85f,M_WHITE);
    h=hm(h,tor(sub(k,v(0,0,0.445f)),0.76f,0.026f)*0.85f,M_METAL);
    float cu=cyl(sub(k,v(0,0,-0.34f)),0.98f,0.25f,0.24f); cu=smax(cu,-cyl(sub(k,v(0,0,-0.6f)),0.52f,0.3f,0.1f),0.12f); h=hm(h,cu*0.85f,M_CUSH);
  } return h;}
static H scene_bud(V p){p=ry(p,-0.62f);p=rx(p,0.16f);p=rz(p,0.22f);H b=bud(p,1);b.d*=0.85f;return b;}
static inline H map(V p){return MODE==0?scene_case(p):MODE==1?scene_head(p):scene_bud(p);}
static V normal(V p){const float e=0.0022f;V a=v(1,-1,-1),b=v(-1,-1,1),c=v(-1,1,-1),d=v(1,1,1);
  return nrm(add(add(mul(a,map(add(p,mul(a,e))).d),mul(b,map(add(p,mul(b,e))).d)),add(mul(c,map(add(p,mul(c,e))).d),mul(d,map(add(p,mul(d,e))).d))));}
static float ao(V p,V n,float sc){float o=0,w=1;for(int i=1;i<=6;i++){float h=sc*(0.02f+0.11f*i*i/4.f);o+=(h-map(add(p,mul(n,h))).d)*w/ (h*1.0f+0.05f)*0.22f;w*=0.86f;}return cl(1-o,0,1);}
static float shadow(V p,V l,float k){float r=1,t=0.04f;for(int i=0;i<90&&t<9;i++){float h=map(add(p,mul(l,t))).d;r=fminf(r,0.5f+0.5f*h*k/t);if(r<0)break;t+=cl(h*0.6f,0.02f,0.22f);}r=cl(r,0,1);return r*r*(3-2*r);}
// studio: a big overhead softbox, a tall strip on the left, a fill on the right, pale floor
static float box(V d,V n,V u,float w,float h,float s){float f=dot(d,n);if(f<=0.02f)return 0;V r=crs(n,u);float x=dot(d,r)/f,y=dot(d,u)/f;
  return (1-sst(w-s,w+s,fabsf(x)))*(1-sst(h-s,h+s,fabsf(y)));}
static float env(V d,float ro){float s=0.05f+ro*1.4f;
  float g=mixf(0.40f,0.80f,sst(-0.7f,0.9f,d.y));
  g+=1.5f*box(d,nrm(v(-0.15f,1,0.35f)),nrm(v(0,-0.33f,1)),1.1f,0.55f,s);
  g+=1.15f*box(d,nrm(v(-1,0.35f,0.55f)),v(0,1,0),0.28f,1.0f,s);
  g+=0.45f*box(d,nrm(v(1,0.2f,0.35f)),v(0,1,0),0.35f,1.1f,s);
  g-=0.34f*(1-sst(0.0f,0.55f+ro,fabsf(d.y+0.12f)))*(0.6f+0.4f*fabsf(d.x));
  return fmaxf(g,0.03f);}
static float occ_ref(V p,V r){float o=1,t=0.10f;for(int i=0;i<40&&t<5;i++){float h=map(add(p,mul(r,t))).d;o=fminf(o,0.5f+0.5f*h*3.5f/t);if(o<0)break;t+=cl(h*0.6f,0.03f,0.3f);}o=cl(o,0,1);return mixf(0.35f,1,o*o*(3-2*o));}

static V shade(V p,V rd,int m){
  V n=normal(p); V r=sub(rd,mul(n,2*dot(rd,n))); float nv=cl(-dot(n,rd),0,1);
  V key=nrm(v(-0.45f,0.95f,0.62f));
  float A=ao(p,n,1.0f); float sh=shadow(add(p,mul(n,0.01f)),key,7.f);
  float kd=cl(dot(n,key)*0.85f+0.15f,0,1)*sh;
  float hemi=0.5f+0.5f*n.y;
  V alb=v(0.93f,0.935f,0.945f); float ro=0.22f,f0=0.045f,sp=1; 
  if(m==M_METAL){alb=v(0.05f,0.05f,0.05f);ro=0.18f;f0=0.72f;}
  if(m==M_TIP){alb=v(0.80f,0.805f,0.82f);ro=0.75f;f0=0.03f;}
  if(m==M_WELL){alb=v(0.83f,0.835f,0.85f);ro=0.6f;f0=0.03f;}
  if(m==M_LIDIN){alb=v(0.86f,0.865f,0.88f);ro=0.6f;f0=0.03f;}
  if(m==M_DARK){alb=v(0.10f,0.10f,0.11f);ro=0.5f;}
  if(m==M_CUSH){alb=v(0.70f,0.71f,0.735f);ro=0.95f;f0=0.02f;}
  if(m==M_LED)return v(0.30f,0.86f,0.42f);
  // diffuse with a touch of light bleeding through white plastic
  V dl=add(mul(v(1.0f,0.992f,0.975f),0.60f*kd),mul(mixv(v(0.60f,0.61f,0.64f),v(0.95f,0.97f,1.0f),hemi),0.60f*(0.27f+0.73f*A)));
  float wrap=cl(dot(n,key)*0.5f+0.5f,0,1); dl=add(dl,mul(v(1.0f,0.95f,0.90f),0.05f*wrap));
  V c=had(alb,dl);
  float fr=f0+(1-f0)*powf(1-nv,5)*(1-0.7f*ro);
  float oc=occ_ref(p,r); float e=env(r,ro)*mixf(oc,1,ro*0.4f);
  c=add(mul(c,1-fr*0.6f),mul(v(1,1,1.01f),fr*e*sp));
  if(m==M_WELL||m==M_LIDIN){c=mul(had(alb,dl),1-0.12f*powf(1-nv,2.2f));return c;}
  if(m==M_WHITE){float e2=env(r,0.05f)*oc; c=add(c,mul(v(1,1,1),0.022f*e2));}
  // edge falloff so white reads on white
  c=mul(c,1-0.20f*powf(1-nv,2.2f));
  return c;}
static inline float tone(float x){x=x*1.02f; x=x<0.72f?x:0.72f+0.28f*(1-expf(-(x-0.72f)/0.28f)); return powf(cl(x,0,1),1/1.45f);}

int main(int c,char**a){ // mode w h ss lid rise floatt out
  MODE=atoi(a[1]);int W=atoi(a[2]),Hh=atoi(a[3]),SS=atoi(a[4]);LID=atof(a[5]);RISE=atof(a[6]);FLOATT=atof(a[7]);
  V ro,ta;float fov;int ground=1;
  if(MODE==0){ro=v(0.0f,5.0f,13.5f);ta=v(0,1.22f,0);fov=0.232f;}
  else if(MODE==1){ro=v(0,1.6f,14.5f);ta=v(0,-0.02f,0);fov=0.232f;GROUND=-2.36f;}
  else {ro=v(0,0.6f,12);ta=v(-0.34f,0.02f,-0.1f);fov=0.118f;ground=0;}
  V f=nrm(sub(ta,ro)),r=nrm(crs(f,v(0,1,0))),u=crs(r,f);
  unsigned char*o=malloc(W*Hh*4);
  #pragma omp parallel for schedule(dynamic,4)
  for(int y=0;y<Hh;y++)for(int x=0;x<W;x++){float R=0,G=0,B=0,Al=0;
    for(int s=0;s<SS*SS;s++){float sx=(s%SS+0.5f)/SS,sy=(s/SS+0.5f)/SS;
      float px=((x+sx)/W*2-1)*fov*W/Hh,py=(1-(y+sy)/Hh*2)*fov; V rd=nrm(add(f,add(mul(r,px),mul(u,py))));
      float t=len(ro)-6.5f;int m=0;float tg=ground&&rd.y<0?(GROUND-ro.y)/rd.y:1e9f;
      for(int i=0;i<150&&t<22;i++){H h=map(add(ro,mul(rd,t)));if(h.d<0.0009f){m=h.m;break;}t+=h.d*0.92f;if(t>tg)break;}
      if(m&&t<tg){V q=shade(add(ro,mul(rd,t)),rd,m);R+=tone(q.x);G+=tone(q.y);B+=tone(q.z);Al+=1;}
      else if(tg<30){V p=add(ro,mul(rd,tg));if(fabsf(p.x)<8&&fabsf(p.z)<6){
        float A=0;for(int i=1;i<=5;i++){float h=0.16f*i;A+=cl((h-map(add(p,v(0,h,0))).d)/h,0,1)*0.2f;}
        float d=map(p).d; float soft=expf(-fmaxf(d,0)*1.35f);
        float al=cl(0.34f*A+0.17f*soft,0,0.6f)*(1-sst(3.0f,6.2f,sqrtf(p.x*p.x*0.62f+p.z*p.z)));al*=1-sst(0.80f,0.985f,(y+0.5f)/Hh);Al+=al;}}
    }
    float n=SS*SS;float al=Al/n;unsigned char*q=o+(y*W+x)*4;
    if(al>0.0005f){q[0]=cl(R/Al*255+.5f,0,255);q[1]=cl(G/Al*255+.5f,0,255);q[2]=cl(B/Al*255+.5f,0,255);q[3]=al*255+.5f;}else memset(q,0,4);}
  FILE*fp=fopen(a[8],"wb");fprintf(fp,"P7\nWIDTH %d\nHEIGHT %d\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n",W,Hh);fwrite(o,4,W*Hh,fp);fclose(fp);return 0;}
