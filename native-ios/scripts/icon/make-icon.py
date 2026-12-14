#!/usr/bin/env python3
"""Draws the Voorraad app icon and writes it into the asset catalog.

The brand mark (an ink box with a strip of yellow label tape, `BrandMark`) drawn as a storage
box with a lid, on tape yellow. Three 1024 px PNGs without an alpha channel: the icon, its dark
appearance and the grey one the system tints. `icon.png` is also copied to the repo's
assets/icon.png, which the React Native build uses.

    python3 native-ios/scripts/icon/make-icon.py      # needs inkscape and ImageMagick (magick)
"""
import os, shutil, subprocess, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
NATIVE = os.path.dirname(os.path.dirname(HERE))
ICONSET = os.path.join(NATIVE, 'App/Resources/Assets.xcassets/AppIcon.appiconset')

def box(body, lid, gap, tape, tape_marks, shadow_opacity):
    return f'''
  <g filter="url(#drop)" opacity="{shadow_opacity}"><rect x="212" y="452" width="600" height="340" rx="64"/></g>
  <!-- lid -->
  <rect x="172" y="262" width="680" height="150" rx="52" fill="{lid}"/>
  <!-- body: square shoulders under the lid, round feet -->
  <path d="M212 436 h600 v292 a64 64 0 0 1 -64 64 h-472 a64 64 0 0 1 -64 -64 z" fill="{body}"/>
  <rect x="212" y="412" width="600" height="24" fill="{gap}"/>
  <!-- label tape -->
  <rect x="332" y="528" width="360" height="156" rx="26" fill="{tape}"/>
  <rect x="332" y="528" width="360" height="156" rx="26" fill="url(#sheen)"/>
  <g fill="{tape_marks}">
    <rect x="376" y="588" width="92" height="36" rx="18"/>
    <rect x="486" y="588" width="36" height="36" rx="18"/>
    <rect x="540" y="588" width="108" height="36" rx="18"/>
  </g>'''

def svg(bg0, bg1, **kw):
    return f'''<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{bg0}"/><stop offset="1" stop-color="{bg1}"/></linearGradient>
    <linearGradient id="sheen" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fff" stop-opacity=".22"/><stop offset=".5" stop-color="#fff" stop-opacity="0"/></linearGradient>
    <filter id="drop" x="-20%" y="-20%" width="140%" height="160%"><feGaussianBlur stdDeviation="26"/><feOffset dy="34"/></filter>
  </defs>
  <rect width="1024" height="1024" fill="url(#bg)"/>
  <g transform="translate(512 512) scale(1.1) translate(-512 -527)">{box(**kw)}
  </g>
</svg>'''

variants = {
  'icon':        svg('#FFDD5C', '#FFC61F', body='#1C211E', lid='#262D29', gap='#0E110F', tape='#FFD23F', tape_marks='#1D1A0E', shadow_opacity='.28'),
  'icon-dark':   svg('#232A26', '#101311', body='#E8ECE8', lid='#F6F8F6', gap='#9BA39D', tape='#F4CA3C', tape_marks='#1D1A0E', shadow_opacity='.5'),
  'icon-tinted': svg('#1A1A1A', '#000000', body='#8E8E8E', lid='#B4B4B4', gap='#4A4A4A', tape='#FFFFFF', tape_marks='#3A3A3A', shadow_opacity='.5'),
}
with tempfile.TemporaryDirectory() as work:
    for name, source in variants.items():
        vector, raster = os.path.join(work, f'{name}.svg'), os.path.join(work, f'{name}.png')
        with open(vector, 'w') as out:
            out.write(source)
        subprocess.run(['inkscape', vector, '--export-type=png', f'--export-filename={raster}', '-w', '1024', '-h', '1024'], check=True, capture_output=True)
        # No alpha channel: App Store Connect refuses an icon with one.
        subprocess.run(['magick', raster, '-background', 'black', '-alpha', 'remove', '-alpha', 'off', '-define', 'png:color-type=2', '-strip', os.path.join(ICONSET, f'{name}.png')], check=True)
        print(f'wrote {os.path.relpath(os.path.join(ICONSET, name + ".png"), os.path.dirname(NATIVE))}')
shutil.copyfile(os.path.join(ICONSET, 'icon.png'), os.path.join(os.path.dirname(NATIVE), 'assets/icon.png'))
print('wrote assets/icon.png')
