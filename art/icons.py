"""Turns the two bud renders from bud.py into assets/app.ico and the tray glyph mask.
python icons.py <icon render> <side render>"""
import sys, math, numpy as np, cairocffi as C
from PIL import Image, ImageFilter, ImageDraw
root = __file__.rsplit('/', 2)[0] if '/' in __file__ else '..'
bud = Image.open(sys.argv[1]).convert('RGBA'); bud = bud.crop(bud.getbbox())
def tile(S, frac):
    s = C.ImageSurface(C.FORMAT_ARGB32, S, S); c = C.Context(s); m = S*.035; w = S-2*m
    for i in range(720):
        t = i*math.pi/360; a, b = math.cos(t), math.sin(t); p = (S/2+w/2*math.copysign(abs(a)**.4, a), S/2+w/2*math.copysign(abs(b)**.4, b)); c.line_to(*p) if i else c.move_to(*p)
    c.close_path(); g = C.LinearGradient(0, m, 0, S-m); g.add_color_stop_rgb(0, .20, .21, .235); g.add_color_stop_rgb(1, .075, .08, .095); c.set_source(g); c.fill()
    im = Image.fromarray(np.frombuffer(bytes(s.get_data()), np.uint8).reshape(S, S, 4)[..., [2, 1, 0, 3]].copy(), 'RGBA')
    h = int(S*frac); b = bud.resize((round(h*bud.width/bud.height), h), Image.LANCZOS); im.alpha_composite(b, ((S-b.width)//2, (S-b.height)//2)); return im
big = tile(1024, .70); big.resize((512, 512), Image.LANCZOS).save('/tmp/icon.png')
sizes = [16, 20, 24, 32, 40, 48, 64, 256]
ims = [tile(1024, .82 if n < 32 else .74 if n < 64 else .70).resize((n, n), Image.LANCZOS) for n in sizes]
ims[-1].save(f'{root}/assets/app.ico', sizes=[(n, n) for n in sizes], append_images=ims[:-1])
# glyph: silhouette, dark grilles cut out, ear tip pulled slightly away so it reads when tiny
a = np.asarray(Image.open(sys.argv[2]).convert('RGBA')).astype(float); lum = a[..., :3].mean(-1); m = a[..., 3].copy()
yy, xx = np.mgrid[0:m.shape[0], 0:m.shape[1]]; box = (xx > .5*m.shape[1]) & (xx < .69*m.shape[1]) & (yy > .3*m.shape[0]) & (yy < .54*m.shape[0]); m[box & (lum < 90)] = 0
W = m.shape[1]; cut = int(W*.712); gap = int(W*.075); o = np.zeros((m.shape[0], W+gap)); o[:, :cut] = m[:, :cut]; o[:, cut+gap:] = m[:, cut:]
# keep only the large grille opening; specks would turn to mush
g = Image.fromarray(o.astype(np.uint8)).filter(ImageFilter.MedianFilter(9)); s = max(g.size); q = Image.new('L', (s, s)); q.paste(g, ((s-g.width)//2, (s-g.height)//2))
q = q.resize((128, 128), Image.LANCZOS); open(f'{root}/assets/glyph.a8', 'wb').write(q.tobytes()); q.save('/tmp/glyph.png')
