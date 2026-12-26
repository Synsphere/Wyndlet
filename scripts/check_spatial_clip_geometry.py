#!/usr/bin/env python3
"""Independent numeric oracle for spatial viewport clipping.

This exercises a Python transcription of the Rust polygon/half-space math,
not the compiled Rust implementation. Compare the resulting solid mesh to
an independent half-space vertex enumeration and triangle-ray intersection.
Only the standard library is required.
"""
from itertools import combinations
from math import atan2, cos, sin, sqrt
from random import Random

EPS=1e-7

def add(a,b): return tuple(x+y for x,y in zip(a,b))
def sub(a,b): return tuple(x-y for x,y in zip(a,b))
def scale(a,t): return tuple(x*t for x in a)
def dot(a,b): return sum(x*y for x,y in zip(a,b))
def cross(a,b): return (a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0])
def length(a): return sqrt(dot(a,a))
def unit(a): return scale(a,1/length(a))
def plane(n,d):
    size=length(n)
    return scale(n,1/size),d/size

def dist(p,v): return dot(p[0],v)+p[1]

BOX=[((1,0,0),.5),((-1,0,0),.5),((0,1,0),.5),((0,-1,0),.5),((0,0,1),.5),((0,0,-1),.5)]
FACES=[((0,0,1),(1,0,0),(0,1,0)),((0,0,-1),(-1,0,0),(0,1,0)),((1,0,0),(0,0,-1),(0,1,0)),((-1,0,0),(0,0,1),(0,1,0)),((0,1,0),(1,0,0),(0,0,-1)),((0,-1,0),(1,0,0),(0,0,1))]

def polygon(poly,p):
    if not poly: return [],[]
    out=[]; cuts=[]; prev=poly[-1]; d0=dist(p,prev)
    for v in poly:
        d1=dist(p,v)
        if (d0>=0)!=(d1>=0):
            x=add(prev,scale(sub(v,prev),max(0,min(1,d0/(d0-d1)))))
            out.append(x); cuts.append(x)
        if d1>=0: out.append(v)
        prev,d0=v,d1
    return out,cuts

def clip_cube(planes):
    faces=[([add(scale(n,.5),add(scale(u,x*.5),scale(v,y*.5))) for x,y in [(-1,-1),(1,-1),(1,1),(-1,1)]],n) for n,u,v in FACES]
    for p in planes:
        next_faces=[]; cap=[]
        for face,n in faces:
            clipped,cuts=polygon(face,p)
            if len(clipped)>=3: next_faces.append((clipped,n))
            for x in cuts:
                if not any(length(sub(x,y))<1e-6 for y in cap): cap.append(x)
        if not next_faces: return []
        if len(cap)>=3:
            n=scale(p[0],-1); u=unit(cross((1,0,0) if abs(n[0])<.8 else (0,1,0),n)); v=cross(n,u)
            c=scale(tuple(map(sum,zip(*cap))),1/len(cap))
            cap.sort(key=lambda x:atan2(dot(sub(x,c),v),dot(sub(x,c),u)))
            next_faces.append((cap,n))
        faces=next_faces
    triangles=[]
    for face,n in faces:
        for i in range(1,len(face)-1):
            a,b,c=face[0],face[i],face[i+1]
            normal=cross(sub(b,a),sub(c,a))
            if dot(normal,normal)>1e-18:
                assert dot(normal,n)>0,('winding',normal,n)
                triangles.append((a,b,c))
    return triangles

# Independent vertex oracle: solve every triple of bounding planes, retain
# only intersections satisfying all ten half spaces. It does not use faces.
def vertices(planes):
    out=[]
    for (a,da),(b,db),(c,dc) in combinations(planes,3):
        det=dot(a,cross(b,c))
        if abs(det)<1e-10: continue
        x=scale(add(add(scale(cross(b,c),-da),scale(cross(c,a),-db)),scale(cross(a,b),-dc)),1/det)
        if all(dist(p,x)>=-EPS for p in planes) and not any(length(sub(x,y))<EPS for y in out): out.append(x)
    return out

# Independent Moller-Trumbore triangle-ray intersection. Rays originate
# outside the cube, so the first triangle intersection must equal ray entry.
def triangle_ray(o,d,tri):
    a,b,c=tri; e1=sub(b,a); e2=sub(c,a); h=cross(d,e2); det=dot(e1,h)
    if abs(det)<1e-11: return None
    s=sub(o,a); u=dot(s,h)/det
    if u<-EPS or u>1+EPS: return None
    q=cross(s,e1); v=dot(d,q)/det
    if v<-EPS or u+v>1+EPS: return None
    t=dot(e2,q)/det
    return t if t>=0 else None

def ray_cube(o,d,planes):
    near,far=0,float('inf')
    for p in BOX+list(planes):
        z=dist(p,o); rate=dot(p[0],d)
        if abs(rate)<1e-8:
            if z<0: return None
        else:
            t=-z/rate
            if rate>0: near=max(near,t)
            else: far=min(far,t)
            if near>far: return None
    return near

def rotate(v,yaw,pitch,roll):
    x,y,z=v
    y,z=cos(pitch)*y-sin(pitch)*z,sin(pitch)*y+cos(pitch)*z
    x,z=cos(yaw)*x+sin(yaw)*z,-sin(yaw)*x+cos(yaw)*z
    return cos(roll)*x-sin(roll)*y,sin(roll)*x+cos(roll)*y,z

def main():
    rng=Random(20261226); cases=0; rays=0; visible=0; caps=0
    for _ in range(600):
        angles=tuple(rng.uniform(-.65,.65) for _ in range(3)); scales=tuple(rng.uniform(.15,4) for _ in range(3))
        # Transform two root-space axes back to local covectors, including
        # anisotropic scale. The viewport is fixed in root coordinates.
        axes=[rotate(tuple(1 if j==i else 0 for j in range(3)),*angles) for i in range(3)]
        x=tuple(axes[i][0]*scales[i] for i in range(3)); y=tuple(axes[i][1]*scales[i] for i in range(3))
        cx,cy=rng.uniform(-2,2),rng.uniform(-2,2); w,h=rng.uniform(.05,2),rng.uniform(.05,2)
        planes=[plane(x,-cx+w),plane(scale(x,-1),cx+w),plane(y,-cy+h),plane(scale(y,-1),cy+h)]
        triangles=clip_cube(planes); ref=vertices(BOX+planes); actual=[v for tri in triangles for v in tri]
        assert bool(triangles)==bool(ref),('empty',planes,ref)
        if triangles: visible+=1
        assert all(all(dist(p,v)>=-EPS for p in BOX+planes) for v in actual)
        assert all(any(length(sub(v,q))<1e-6 for q in actual) for v in ref),('missing vertex',planes)
        caps+=sum(1 for tri in triangles if any(all(abs(dist(p,v))<EPS for v in tri) for p in planes))
        cases+=1
        # Include aimed rays towards the visible convex hull, plus misses.
        targets=[scale(tuple(map(sum,zip(*ref))),1/len(ref))] if ref else []
        targets += [tuple(rng.uniform(-.9,.9) for _ in range(3)) for _ in range(15)]
        for target in targets:
            o=scale(unit(tuple(rng.uniform(-1,1) for _ in range(3))),3.)
            d=scale(sub(target,o),rng.uniform(.2,3.))
            hit=ray_cube(o,d,planes)
            hits=[t for tri in triangles if (t:=triangle_ray(o,d,tri)) is not None]
            expected=min(hits) if hits else None
            assert (hit is None)==(expected is None),(planes,o,d,hit,expected)
            if hit is not None: assert abs(hit-expected)<1e-6,(hit,expected)
            rays+=1
    print(f'{cases} clipping configurations, {visible} visible solids, {caps} cap triangles, {rays} ray comparisons passed')

if __name__=='__main__': main()
