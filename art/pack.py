"""PNG frames -> trimmed-edge WebP. Fades the floor shadow out before it meets the picture edge."""
import sys, os, subprocess
import numpy as np
from PIL import Image
src, dst = sys.argv[1:3]
for f in sorted(os.listdir(src)):
    if not f.endswith('.png'): continue
    a = np.asarray(Image.open(os.path.join(src, f)).convert('RGBA')).astype(np.float32)
    h, w = a.shape[:2]
    y, x = np.mgrid[0:h, 0:w].astype(np.float32); e = np.minimum(np.minimum(x, w-1-x)/110, (h-1-y)/60).clip(0, 1); e = e*e*(3-2*e)
    shadow = (a[..., :3].max(-1) < 26) & (a[..., 3] < 250)
    a[..., 3] = np.where(shadow, a[..., 3]*e*.8, a[..., 3])
    t = '/tmp/pack.png'; Image.fromarray(a.round().astype(np.uint8)).save(t)
    subprocess.run(['cwebp', '-quiet', '-q', '86', '-alpha_q', '90', '-m', '6', t, '-o', f'{dst}{f[:2]}.webp'], check=True)
