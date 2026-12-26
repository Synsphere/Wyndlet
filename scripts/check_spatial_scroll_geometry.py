#!/usr/bin/env python3
"""Independent arithmetic check of smooth MediaSlide layout, not a Rust build."""
import itertools
import math


def clip(x, y, w, h, viewport):
    vx, vy, vw, vh = viewport
    l, t, r, b = max(x, vx), max(y, vy), min(x+w, vx+vw), min(y+h, vy+vh)
    if r-l < 10 or b-t < 10:
        return None
    assert vx <= l < r <= vx+vw and vy <= t < b <= vy+vh
    assert 0 <= l < r <= 1000 and 0 <= t < b <= 560
    return l, t, r-l, b-t


def cells(total, visible, pitch, position):
    position = min(max(0., position), max(0, total-visible))
    first = math.floor(position)
    for i in range(first, min(total, first+visible+(position % 1 != 0))):
        # Rust round is away from zero at half, unlike Python's round.
        x = (i-position)*pitch
        yield i, int(math.copysign(math.floor(abs(x)+0.5), x))


def preview_bytes(w, h):
    aspect = w*0.9/(h*0.68)
    a = 256/aspect if aspect >= 1 else 256*aspect
    return 256*max(1,min(256,math.floor(a+0.5)))*4


def run():
    cases = max_nodes = max_bytes = max_cards = 0
    for mode,size,flags,tree_edge,info_width,gap_step,position in itertools.product(
        range(4),range(3),range(128),(220,252,300),(140,180,200),range(5),(0.,.125,.5,.875,20.5)
    ):
        tree, info, options, nav, hidden, expanded, tilt = (bool(flags & (1<<i)) for i in range(7))
        stage = mode == 3 and not hidden
        full = stage and expanded
        tree = tree and not full
        info = info and not full
        gallery = mode >= 2
        toolbar = 3 if nav else 8 if options else 10
        top = 14+(32 if nav else 48)+40
        left, right = (tree_edge if tree else 10), (990-info_width if info else 990)
        width, height = right-left, 486-top
        length = (8,6,4)[size] if gallery else 6
        nodes = toolbar+2+6
        bytes_ = 2*200*40*4 if options and not nav else 0
        if stage:
            nodes += 4 if full else 5
            bytes_ += 256*256*4  # selected stage, worst-case image
        reserve = 0
        if not full:
            gh = (110 if stage else height)-24
            gt = 486-110 if stage else top
            nodes += 1
            bytes_ += preview_bytes(width,18)
            if stage:
                capacity = 40-(toolbar+2+5+1+6+(3 if info else 0)+(5 if tree else 0))
                cols, rows = min(length,max(1,capacity-1)), 1
            elif gallery:
                cols, rows = length//2, 2
            else:
                cols, rows = 1, length
            cw,ch = width//cols,gh//rows
            gap = 4+gap_step*4 if gallery else 4
            w,h = cw-gap,ch-gap
            assert w>=10 and h>=10
            viewport = left,gt,cw*cols,ch*rows
            total,visible,lanes = (101,cols,1) if stage else (math.ceil(101/cols),rows,cols)
            pitch = cw if stage else ch
            card_count = 0
            for unit,offset in cells(total,visible,pitch,position):
                for lane in range(lanes):
                    if unit*lanes+lane>=101: continue
                    x,y = (offset,0) if stage else (lane*cw,offset)
                    rect=clip(left+gap//2+x,gt+gap//2+y,w,h,viewport)
                    if rect is None: continue
                    assert rect[1]+rect[3]<=gt+gh
                    card_count+=1
            maximum = (visible+1)*lanes
            assert card_count<=maximum<=12
            reserve=maximum-card_count
            nodes+=card_count
            if gallery: bytes_+=card_count*256*256*4
            max_cards=max(max_cards,card_count)
        if info: nodes+=3
        if tree:
            budget=nodes+reserve
            slots=min(7,max(0,40-budget-3)//2)
            assert slots>=1,(mode,size,flags,tree_edge,info_width,position,budget)
            nav_buttons=budget+3+slots*2+2<=40
            visible=max(1,slots-1)
            bh=height-(76 if nav_buttons else 40)
            rs=bh//visible
            viewport=10,top+36,left-38,rs*visible
            nodes+=3
            bytes_+=preview_bytes(14,bh)
            offset=math.floor(position+0.5) if slots<=1 else position
            for _,y in list(cells(101,visible,rs,offset))[:slots]:
                for indent in (0,60):
                    toggle=clip(10+indent,top+36+y,28,rs-4,viewport)
                    row=clip(42+indent,top+36+y,left-76-indent,rs-4,viewport)
                    assert (toggle is None)==(row is None)
                    if row: assert row[0]+row[2]<=left-28
                if row: nodes+=2
            if nav_buttons: nodes+=2
        assert nodes<=40,(mode,size,flags,position,nodes)
        assert bytes_<=4*1024*1024,(mode,size,flags,position,bytes_)
        cases+=1; max_nodes=max(max_nodes,nodes); max_bytes=max(max_bytes,bytes_)
    print(f'PASS: {cases:,} fractional layout cases; {max_nodes}/40 nodes; {max_bytes:,}/4,194,304 preview bytes; {max_cards} visible cards maximum.')


if __name__ == '__main__':
    run()
