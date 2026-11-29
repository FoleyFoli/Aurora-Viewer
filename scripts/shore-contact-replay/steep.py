#!/usr/bin/env python3
"""Measure calm steep-bank color and generate the v43/v44 equal-scale comparison.

Requires NumPy and Pillow. Pass the two raw render directories and a shared
output stem. See README.md for the fixed replay inputs. Measures color
relative to the exact opaque pixel in each composited frame.
"""
import argparse
import json
from pathlib import Path
import numpy as np
from PIL import Image, ImageDraw, ImageFont

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("v43",type=Path)
parser.add_argument("v44",type=Path)
parser.add_argument("output_stem",type=Path)
parser.add_argument("--v43-air",type=Path)
parser.add_argument("--v44-air",type=Path)
args=parser.parse_args()
w,h=320,192
grade=.5
luma=np.array([.2126,.7152,.0722])
sky=np.array([.17,.27,.41],np.float32)
phase_ids=range(0,24,2)

def neighbors(mask):
    out=np.zeros_like(mask)
    out[1:] |= mask[:-1]
    out[:-1] |= mask[1:]
    out[:,1:] |= mask[:,:-1]
    out[:,:-1] |= mask[:,1:]
    return out

def display(rgb):
    return np.round(np.clip(rgb,0.,1.)**(1/2.2)*255).astype(np.uint8)

def area():
    # Ray/plane intersection at pixel centre using the CLOSE camera.
    eye=np.array([256.8,249.3,20.95])
    target=np.array([255.7,251.8,20.])
    unit=lambda q: q/np.linalg.norm(q)
    f=unit(target-eye); right=unit(np.cross(f,[0,0,1])); up=unit(np.cross(right,f))
    y,x=np.mgrid[:h,:w]+.5
    scale=np.tan(np.radians(55/2))
    ray=f+(2*x/w-1)[...,None]*scale*(w/h)*right+(1-2*y/h)[...,None]*scale*up
    t=(20.+(eye[0]-256.)*grade-eye[2])/(ray[...,2]-grade*ray[...,0])
    p=eye+t[...,None]*ray
    roi=(t>0) & (abs(p[...,0]-256.)<.60) & (abs(p[...,1]-252.)<6.)
    roi[[0,-1]]=False; roi[:,[0,-1]]=False
    return roi

def read(directory,air):
    layout=(directory/'layout.txt').read_text().splitlines()[0].split()
    assert list(map(float,layout))==[w,h,grade]
    roi=area(); prev=None; reports={}; frames=[]; edges=[]; retreat_counts=[]
    for phase in phase_ids:
        data=np.fromfile(directory/f'frame-{phase:02d}.rgba32f',dtype='<f4').reshape(3,h,w,4)
        assert np.isfinite(data).all()
        rgb,surface,bed=data[0,:,:,:3],data[1],data[2,:,:,:3]
        wet=surface[...,3]>.5
        solid=np.any(bed!=sky,axis=2)
        usable=wet & roi & solid
        first=usable & neighbors(~wet & solid)
        newly_dry=np.zeros_like(wet) if prev is None else prev & ~wet & roi & solid
        retreat=first & neighbors(newly_dry)
        rings=[first];withdrawn=[retreat]
        for j in range(3):
            rings.append(usable & neighbors(rings[-1]) & ~np.logical_or.reduce(rings))
            withdrawn.append(rings[-1] & neighbors(withdrawn[-1]))
        bands={"first_wet_pixel":first,"second_through_fourth_wet_pixels":np.logical_or.reduce(rings[1:]),
               "retreat_first_wet_pixel":retreat,"retreat_second_through_fourth_wet_pixels":np.logical_or.reduce(withdrawn[1:])}
        d=rgb-bed
        dl=d@luma; blue=d[...,2]-d[...,0]
        disp=(display(rgb).astype(float)-display(bed))@luma
        for name,mask in bands.items():
            reports.setdefault(name,[]).append(np.stack([dl[mask],blue[mask],disp[mask]],axis=1))
        # Preserve the sign of the actual visible contact jump, even when
        # both colors are already present in the opaque receiver texture.
        dry=(~wet & solid).astype(np.float32)
        weight=np.zeros_like(dry)
        total=np.zeros_like(rgb)
        for axis in (0,1):
            for offset in (-1,1):
                local=np.roll(dry,offset,axis=axis)
                weight+=local
                total+=local[...,None]*np.roll(rgb,offset,axis=axis)
        adjacent=total/np.maximum(1.,weight[...,None])
        for name,a,b,m in [
            ("wet_color_minus_adjacent_dry_color",rgb,adjacent,first),
            ("underlying_opaque_color_minus_adjacent_dry_color",bed,adjacent,first),
            ("retreat_wet_color_minus_adjacent_dry_color",rgb,adjacent,retreat)]:
            d=a-b
            dc=(display(a).astype(float)-display(b))@luma
            reports.setdefault(name,[]).append(np.stack([(d@luma)[m],(d[...,2]-d[...,0])[m],dc[m]],axis=1))
        if air is not None:
            clear=np.fromfile(air/f'frame-{phase:02d}.rgba32f',dtype='<f4').reshape(3,h,w,4)
            assert np.array_equal(wet,clear[1,:,:,3]>.5)
            for name,mask,source,other in [
                ("just_uncovered_dry_vs_air_only",newly_dry,rgb,clear[0,:,:,:3]),
                ("all_dry_within_bank_cut_vs_air_only",~wet & solid & roi,rgb,clear[0,:,:,:3]),
                ("retreat_opaque_at_first_wet_pixel_vs_air_only",retreat,bed,clear[2,:,:,:3])]:
                dc=source-other
                delta_display=(display(source).astype(float)-display(other))@luma
                reports.setdefault(name,[]).append(np.stack([(dc@luma)[mask],
                          (dc[...,2]-dc[...,0])[mask],delta_display[mask]],axis=1))
        retreat_counts.append(int(retreat.sum()))
        frames.append(display(rgb));edges.append(first)
        prev=wet
    result={}
    for name, parts in reports.items():
        batch=np.concatenate(parts)
        if batch.shape[0]==0:
            result[name]={"samples":0}
            continue
        dy,blue,display_codes=batch.T
        result[name]={"samples":len(dy),"mean_signed_linear_luma":float(dy.mean()),"min_signed_linear_luma":float(dy.min()),
                      "p05_signed_linear_luma":float(np.percentile(dy,5)),"p50_signed_linear_luma":float(np.median(dy)),
                      "p95_signed_linear_luma":float(np.percentile(dy,95)),"p95_absolute_linear_luma":float(np.percentile(abs(dy),95)),
                      "count_darker_by_0p01_linear_luma":int((dy<-.01).sum()),
                      "count_darker_by_0p03_linear_luma":int((dy<-.03).sum()),
                      "min_display_luma_delta_codes":float(display_codes.min()),
                      "p95_blue_minus_red_delta":float(np.percentile(blue,95)),
                      "count_darker_0p01_and_bluer_0p01":int(((dy<-.01)&(blue>.01)).sum())}
    hashes={}
    if (directory/'input.txt').exists():
        for line in (directory/'input.txt').read_text().splitlines():
            digest,name=line.split(None,1); hashes[Path(name).name]=digest
    return result,frames,edges,retreat_counts,hashes

old,new=read(args.v43,args.v43_air),read(args.v44,args.v44_air)
score=np.minimum(old[3],new[3])
idx=int(np.argmax(score))
assert score[idx]>0, "no common retreat observed"
# Crop around the near end of the coast at a fixed screen row, independently
# of its luminance. Reuse the exact old/new screen coordinates and scale.
row=int(.76*h); ys,xs=np.where(old[2][idx]|new[2][idx])
center=int(np.median(xs[np.abs(ys-row)<=2]))
left=int(np.clip(center-56,0,w-112)); top=int(np.clip(row-24,0,h-48))
crop=(left,top,left+112,top+48)
records={"scope":"Production water/terrain materials in an offscreen 320 × 192 raster. Fixed 1:2 surveyed ochre bank, eye 0.95 m above datum looking along the bank, macro 0.45, micro 0.60, foam off, fixture haze off, water fog on. Twelve samples from 0.0 to 6.6 s at 0.6 s intervals. Comparison uses identical mesh, camera, light, survey, clock and raster program with each release's shaders. Different coastal motion legitimately shifts wet pixels between versions.",
         "method":"Water ownership comes from a second attachment. Subtract the opaque scene at the exact pixel from composited RGB. First wet pixels have a four-neighbor dry receiver. The adjacent band extends 1–3 four-neighbor steps farther into the water. Local retreat requires the adjacent dry receiver to have belonged to water at the preceding sample. Only the planar bank within 0.6 m cross-shore and 6 m alongshore is measured; the marker and sky sit outside that cut. Negative signed luma means the water darkens the opaque terrain. Blue shift is the blue-minus-red chroma change. Display luma uses an identical gamma 2.2 transfer on each RGB before weighting. Cross-edge rows subtract the mean dry color of immediately adjacent dry receivers, exposing a visible contrast that the water-to-opaque comparison alone cannot detect. Optional dry-vs-air rows compare newly uncovered or dry ground to its same-pixel, same-time air-only reference.",
         "photo_selection":"Largest smaller count of locally retreating first wet pixels across the two revisions, independent of color. The lower panels use an identical crop of the upper native images.",
         "selected_time_s":round(idx*.6,2),"crop_native_xyxy":crop,"v43":old[0],"v44":new[0],
         "locally_retreating_first_wet_pixels_by_frame":{"v43":old[3],"v44":new[3]},
         "shader_sha256":{"v43":old[4],"v44":new[4]}}
args.output_stem.with_suffix('.json').write_text(json.dumps(records,indent=2)+'\n')

def font(size,bold=False):
    for name in (("DejaVuSans-Bold.ttf","arialbd.ttf") if bold else ("DejaVuSans.ttf","arial.ttf")):
        try: return ImageFont.truetype(name,size)
        except OSError: pass
    return ImageFont.load_default()

canvas=Image.new('RGB',(1032,566),'#14191d')
draw=ImageDraw.Draw(canvas)
draw.text((25,16),"Calm water on a steep bank",font=font(25,True),fill='#f6f5f2')
draw.text((25,50),f"Surveyed 1:2 grade   ·   Camera 0.95 m above water   ·   Foam off   ·   Shared clock {idx*.6:.1f} s",
          font=font(14),fill='#c6cbc9')
for label,x,rec in [('v43',25,old),('v44',527,new)]:
    draw.text((x,80),label,font=font(17,True),fill='#f0efed')
    im=Image.fromarray(rec[1][idx])
    canvas.paste(im.resize((480,288),Image.Resampling.BILINEAR),(x,106))
    draw.rectangle((x+left*1.5,106+top*1.5,x+(left+112)*1.5,106+(top+48)*1.5),outline='#f4dc8d',width=1)
    canvas.paste(im.crop(crop).resize((336,144),Image.Resampling.NEAREST),(x,405))
    draw.text((x+349,408),"3× detail",font=font(13),fill='#c6cbc9')
canvas.save(args.output_stem.with_suffix('.png'))
