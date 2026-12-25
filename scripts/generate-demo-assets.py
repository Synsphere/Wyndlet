#!/usr/bin/env python3
"""Regenerate deterministic synthetic app screens (requires Pillow and DejaVu fonts).
No host files, network, terminal, or performance metrics are read.
"""
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

OUT = Path(__file__).resolve().parents[1] / 'crates/viewer/assets'
OUT.mkdir(parents=True, exist_ok=True)
W, H = 960, 560
BG = '#111b2a'
FG = '#e7effa'
MUTED = '#9bacbf'
LINE = '#2e4156'
ACCENTS = ['#60d9ce', '#8cb9ff', '#f9c879', '#c6a5ff']

def font(size, bold=False, mono=False):
    name = 'DejaVuSansMono' if mono else 'DejaVuSans'
    return ImageFont.truetype(name + ('-Bold' if bold else '') + '.ttf', size)

def text(d, xy, value, size=20, fill=FG, bold=False, mono=False):
    d.text(xy, value, font=font(size, bold, mono), fill=fill)

def canvas(name, detail, accent):
    im = Image.new('RGBA', (W,H), BG)
    d = ImageDraw.Draw(im)
    d.rectangle((0,0,W,82), fill='#1d2c40')
    d.rectangle((0,0,7,82), fill=accent)
    text(d,(25,15),name,30,bold=True)
    text(d,(26,52),detail,17,MUTED)
    d.rectangle((0,H-38,W,H), fill='#1d2c40')
    text(d,(24,H-30),'BUILT-IN DEMO  /  STATIC CONTENT',15,MUTED,True)
    return im,d

def save(im, name):
    im.save(OUT / (name+'.png'), optimize=True)

im,d=canvas('Terminal','Local demonstration  /  no shell connection',ACCENTS[0])
for i,(s,c) in enumerate([
    ('wyndlet@demo:~$ overview', ACCENTS[0]),
    ('Wyndlet / development preview', FG),
    ('',FG),
    ('  renderer       Bevy + wgpu', FG),
    ('  window model   independent 3D entities', FG),
    ('  surfaces       built-in static applications', FG),
    ('  Xpra backend   not connected', MUTED),
    ('',FG),
    ('wyndlet@demo:~$ _', ACCENTS[0]),
]):
    text(d,(31,106+i*42),s,23,c,mono=True)
save(im,'terminal')

im,d=canvas('Files','Example workspace  /  sample file inventory',ACCENTS[1])
d.rectangle((0,82,222,H-39), fill='#182638')
for i,s in enumerate(['Overview','Documents','Projects','Assets','Downloads']):
    y=114+i*58
    if i==2: d.rounded_rectangle((12,y-9,208,y+37),radius=8,fill='#2b4765')
    text(d,(29,y),s,20,FG if i==2 else MUTED,bold=i==2)
text(d,(248,102),'Projects / demo',23,bold=True)
for i,(name,kind,size) in enumerate([('Wyndlet','Folder','—'),('README.md','Markdown','4 KB'),('scene.glb','3D model','128 KB'),('theme.toml','Theme','2 KB'),('preview.png','Image','96 KB')]):
    y=158+i*66
    d.line((243,y-7,934,y-7),fill=LINE,width=1)
    d.rounded_rectangle((248,y+4,273,y+28),radius=4,fill=ACCENTS[1])
    text(d,(288,y),name,22)
    text(d,(625,y+3),kind,18,MUTED)
    text(d,(823,y+3),size,18,MUTED)
save(im,'files')

im,d=canvas('Monitor','Illustrative metrics  /  not actual telemetry',ACCENTS[2])
for i,(title,val,unit,col) in enumerate([('CPU','18','%',ACCENTS[0]),('GPU','31','%',ACCENTS[1]),('MEMORY','42','%',ACCENTS[2])]):
    x=24+i*312
    d.rounded_rectangle((x,104,x+288,245),radius=10,fill='#202f42')
    text(d,(x+17,119),title,19,MUTED,True)
    text(d,(x+17,148),val+unit,40,col,True)
    d.rounded_rectangle((x+17,215,x+269,226),radius=5,fill='#35495f')
    d.rounded_rectangle((x+17,215,x+17+int(252*int(val)/100),226),radius=5,fill=col)
text(d,(24,265),'Frame activity  /  synthetic series',20,bold=True)
for y in range(308,486,44):d.line((25,y,934,y),fill=LINE)
for j,series in enumerate([[20,24,16,27,35,25,18,22,32,28,40,22,18,27,34,22,18], [45,30,32,48,40,60,49,35,34,47,45,52,28,46,39,31,42]]):
    pts=[(25+i*56,486-v*2.6) for i,v in enumerate(series)]
    d.line(pts,fill=ACCENTS[j],width=4,joint='curve')
save(im,'monitor')

im,d=canvas('Notes','Welcome  /  Wyndlet quick guide',ACCENTS[3])
text(d,(28,109),'A desktop made of real objects.',29,bold=True)
for i,(name,desc) in enumerate([('MOVE','Drag a title bar with the left mouse button.'),('ROTATE','Right-drag any part of a visible window.'),('RESIZE','Drag the lower-right corner handle.'),('RESTORE','Click a dock button, or press 1 through 4.'),('RESET','Press R to reset the original arrangement.')]):
    y=174+i*62
    d.rounded_rectangle((28,y,153,y+37),radius=5,fill='#332b4b')
    text(d,(39,y+6),name,17,ACCENTS[3],True)
    text(d,(173,y+5),desc,21)
save(im,'notes')
