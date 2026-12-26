#!/usr/bin/env python3
"""Independent CLIP2 visible-volume oracle (Python, not the Rust binary).

Compare the clipper transcription with independent intersections of plane
triples. The signed-coordinate and pose tests use deterministic fixtures.
"""
from random import Random
from math import radians
from check_spatial_clip_geometry import BOX, add, scale, plane, rotate, dot, vertices, clip_cube, length, sub


def encode(rect):
    x,y,w,h=rect
    valid=lambda a,b: -1000<=a<=2000 and -560<=b<=1120
    if not (10<=w<=1000 and 10<=h<=560 and valid(x,y) and valid(x+w,y+h)):
        return None
    return x&65535,y&65535,w,h


def signed(v): return v if v<32768 else v-65536


def check_pose(center, axes, extent, viewport):
    x,y,w,h=viewport
    normals=((1,0,0),(-1,0,0),(0,1,0),(0,-1,0))
    biases=(500-x,x+w-500,y+h-280,280-y)
    planes=[plane(tuple(dot(n,a)*2*e for a,e in zip(axes,extent)),dot(n,center)+b)
            for n,b in zip(normals,biases)]
    # Independent reference: intersect all ten halfspaces by plane triples.
    ref=vertices(BOX+planes)
    mesh=[p for t in clip_cube(planes) for p in t]
    assert bool(mesh)==bool(ref), (center,extent,viewport)
    def world(v):
        return tuple(center[i]+sum(axes[j][i]*extent[j]*2*v[j] for j in range(3)) for i in range(3))
    def enclosed(p):
        x,y,z=world(p)
        return -500.001<=x<=500.001 and -280.001<=y<=280.001 and -.001<=z<=180.001
    assert all(enclosed(v) for v in mesh)==all(enclosed(v) for v in ref)
    assert all(any(length(sub(v,q))<1e-6 for q in mesh) for v in ref)
    return bool(ref), all(enclosed(v) for v in ref)


def main():
    rng=Random(20261226)
    counts=[0,0,0]
    for _ in range(1200):
        w,h=rng.randint(10,1000),rng.randint(10,560)
        x,y=rng.randint(-1000,2000-w),rng.randint(-560,1120-h)
        encoded=encode((x,y,w,h))
        assert encoded is not None and (signed(encoded[0]),signed(encoded[1]),*encoded[2:])==(x,y,w,h)
        center=(x+w/2-500,280-y-h/2,rng.uniform(-35,215))
        angles=tuple(radians(rng.uniform(-30,30)) for _ in range(3))
        axes=[rotate(tuple(1 if i==j else 0 for j in range(3)),*angles) for i in range(3)]
        extent=(w/2,h/2,rng.uniform(.5,36))
        vx,vy=rng.randrange(500),rng.randrange(280)
        rect=(vx,vy,rng.randint(1,1000-vx),rng.randint(1,560-vy))
        visible,valid=check_pose(center,axes,extent,rect)
        counts[0 if not visible else 1 if valid else 2]+=1
    for r in [(-1001,0,20,20),(0,-561,20,20),(1990,0,20,20),(0,1110,20,20),(0,0,-20,20),(0,0,1001,20),(2**31-1,0,20,20)]:
        assert encode(r) is None
    # Exact outer-edge filmstrip configuration used in the Rust integration
    # test: selected card at half-cell scroll, 4 columns, no sidebars.
    # The selected card is pitched -6 degrees under a +12 degree gallery.
    w=980//4-8; h=86-8; x=10+4-122; y=376+4
    assert x<0 and x+w>10
    def apply_rot(p,pivot,angles,shift):
        return add(add(pivot,rotate(sub(p,pivot),*angles)),shift)
    base=(x+w/2-500,280-y-h/2,3+38/2)
    group=(x+w//2-500,280-y-h//2,25)
    parent=(0,280-(376+86//2),35)
    a=(0,radians(-6),0); b=(0,radians(12),0)
    center=apply_rot(apply_rot(base,group,a,(0,0,24)),parent,b,(0,0,12))
    axes=[rotate(rotate(tuple(1 if i==j else 0 for j in range(3)),*a),*b) for i in range(3)]
    assert check_pose(center,axes,(w/2,h/2,19),(10,376,980,86))==(True,True)
    assert all(counts),counts
    print(f'{sum(counts)} signed poses: {counts[0]} excluded, {counts[1]} valid visible, {counts[2]} invalid depth; signed filmstrip fixture passed')

if __name__=='__main__': main()
