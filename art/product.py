"""Renders the card artwork from the supplied 3D models with Blender's Cycles (pip install bpy).
python product.py <model.glb> <a4|p3|a2|max> <out dir> [frame ...]"""
import bpy, sys, math, os
import numpy as np
from mathutils import Vector, Matrix
src, kind, out = sys.argv[1:4]; only = [int(x) for x in sys.argv[4:]]
N = 24
bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.import_scene.gltf(filepath=src)
sc = bpy.context.scene; bpy.context.view_layer.update()
ms = [o for o in sc.objects if o.type == 'MESH']
def verts(o):
    a = np.empty(len(o.data.vertices)*3, np.float32); o.data.vertices.foreach_get('co', a)
    m = np.array(o.matrix_world); return a.reshape(-1, 3) @ m[:3, :3].T + m[:3, 3]
V = {o.name: verts(o) for o in ms}
lo = {k: v.min(0) for k, v in V.items()}; hi = {k: v.max(0) for k, v in V.items()}
base = {o.name: o.matrix_world.copy() for o in ms}
for o in ms: o.parent = None; o.matrix_world = base[o.name]
def rx(a): return Matrix.Rotation(a, 4, 'X')
def about(R, p): return Matrix.Translation(p) @ R @ Matrix.Translation(-p)
def cube(names): return np.concatenate([V[n] for n in names])
def ease(a, b, x): x = max(0, min(1, (x-a)/(b-a))); return x*x*x*(x*(6*x-15)+10)
def out3(a, b, x): x = max(0, min(1, (x-a)/(b-a))); return 1-(1-x)**3
size = 1.0; lid = []; buds = {-1: [], 1: []}
if kind in ('a4', 'p3'):
    cut = .0195 if kind == 'a4' else .0078
    for n in V:
        if lo[n][1] > .0065 and hi[n][2] > .003 and hi[n][2] < .031 and hi[n][1] > .0095 and not (kind == 'p3' and lo[n][2] > .006): lid.append(n)
        elif lo[n][2] > cut: buds[-1 if (lo[n][0]+hi[n][0]) < 0 else 1].append(n)
    shell = max(lid, key=lambda n: np.prod(hi[n]-lo[n]))
    case = [n for n in V if n not in lid and n not in buds[1] and n not in buds[-1]]
    body = max(case, key=lambda n: np.prod(hi[n]-lo[n]))
    P = V[shell][::7]; w = hi[body][1]-lo[body][1]
    best = min(np.arange(60, 140, .5), key=lambda d: abs(np.ptp(P @ np.array(rx(math.radians(d)))[1, :3])-w) + .3*np.ptp(P @ np.array(rx(math.radians(d)))[2, :3]))
    A = math.radians(best); R = np.array(rx(A))[:3, :3]; Q = P @ R.T
    t = np.array([0, (hi[body][1]+lo[body][1])/2-(Q[:, 1].max()+Q[:, 1].min())/2, hi[body][2]-Q[:, 2].min()])
    M = np.eye(2)-R[1:, 1:]; py, pz = np.linalg.solve(M, t[1:]); piv = Vector((0, py, pz))
    print('LID angle', best, 'pivot', piv, 'n', len(lid), len(buds[1]), len(buds[-1]), len(case))
    park = {}
    for s in (1, -1):
        B = cube(buds[s])[::11]; c = (B.max(0)+B.min(0))/2; opt = None
        for d in range(-120, 121, 3):
            m = np.array(Matrix.Rotation(math.radians(d), 3, 'Z')); q = (B-c) @ m.T; e = np.ptp(q[:, 1])+.35*np.ptp(q[:, 0])
            if opt is None or e < opt[0]: opt = (e, d, np.ptp(q[:, 1]), np.ptp(q[:, 0]))
        d = opt[1]; q = (B-c) @ np.array(Matrix.Rotation(math.radians(d), 3, 'Z')).T
        ctr = (q.max(0)+q.min(0))/2; bw = hi[body][0]*.96-q[:, 0].max()*1 
        goal = np.array([s*min(abs(c[0]), bw)-ctr[0], (hi[body][1]+lo[body][1])/2-ctr[1], hi[body][2]-.0015-q[:, 2].max()])
        park[s] = (math.radians(d), Vector(c), Vector(goal)); print('BUD', s, opt, 'case w', w)
    lift = Vector((0, 0, -.004 if kind == 'a4' else -.004))
elif kind == 'a2':
    body = 'Object_29'
    for n in V:
        if abs(lo[n][0]+hi[n][0])/2 > .33: buds[-1 if lo[n][0] < 0 else 1].append(n)

def pose(i):
    x = i/(N-1)
    if kind in ('a4', 'p3'):
        a = A*(1-ease(0, .60, x))
        for n in lid: sc.objects[n].matrix_world = about(rx(a), piv) @ base[n]
        r = .5*ease(.26, 1, x)+.5*out3(.30, 1, x); yaw = ease(.45, 1, x)
        for s in (1, -1):
            d, c, g = park[s]; pos = g.lerp(c+lift, r)
            pos = Vector((g.x+(c.x-g.x)*yaw, g.y+(c.y-g.y)*yaw, g.z+(c.z+lift.z-g.z)*r))
            T = Matrix.Translation(pos) @ Matrix.Rotation(d*(1-yaw), 4, 'Z') @ Matrix.Translation(-c)
            for n in buds[s]: sc.objects[n].matrix_world = T @ base[n]
    elif kind == 'a2':
        r = .5*ease(.05, 1, x)+.5*out3(.05, 1, x)
        for s in (1, -1):
            B = cube(buds[s]); c = (B.max(0)+B.min(0))/2; home = Vector((s*.12, .30, -.06)); end = Vector((s*.425, .16, -.10))
            T = Matrix.Translation(home.lerp(end, r)) @ Matrix.Rotation(math.radians(s*-24*r), 4, 'Z') @ Matrix.Scale(1.18, 4) @ Matrix.Translation(-Vector(c))
            for n in buds[s]: sc.objects[n].matrix_world = T @ base[n]

pose(N-1); bpy.context.view_layer.update()
def bounds():
    L, H = np.full(3, 1e9), np.full(3, -1e9)
    for o in ms:
        m = np.array(o.matrix_world); b = np.array([list(c)+[1] for c in o.bound_box]) @ m.T; L = np.minimum(L, b[:, :3].min(0)); H = np.maximum(H, b[:, :3].max(0))
    return L, H
L, H = bounds(); C = Vector((L+H)/2); S = float(max((H-L)[0], (H-L)[2]*1.35))
if kind == 'max':
    for o in ms: o.matrix_world = about(Matrix.Rotation(math.radians(-28), 4, 'Z'), C) @ o.matrix_world

# plastic: keep each part's own colour, tame pure white so highlights have somewhere to go
for m in bpy.data.materials:
    if not m.node_tree: continue
    for b in m.node_tree.nodes:
        if b.type != 'BSDF_PRINCIPLED': continue
        c = b.inputs['Base Color']
        if not c.is_linked:
            v = list(c.default_value); k = .80/max(v[:3]) if min(v[:3]) > .80 else 1; c.default_value = [v[0]*k, v[1]*k, v[2]*k, 1]
            if min(v[:3]) > .7 and b.inputs['Metallic'].default_value < .3:
                b.inputs['Roughness'].default_value = max(.16, min(.30, b.inputs['Roughness'].default_value))

w = bpy.data.worlds.new('w'); sc.world = w
if w.node_tree is None: w.use_nodes = True
w.node_tree.nodes['Background'].inputs[0].default_value = (.93, .95, 1, 1); w.node_tree.nodes['Background'].inputs[1].default_value = .44
def area(loc, sx, sy, e, col=(1, 1, 1)):
    l = bpy.data.lights.new('a', 'AREA'); l.shape = 'RECTANGLE'; l.size = sx*S; l.size_y = sy*S; l.energy = e*S*S; l.color = col
    o = bpy.data.objects.new('a', l); sc.collection.objects.link(o); o.location = C+Vector(loc)*S; o.rotation_euler = (C-o.location).to_track_quat('-Z', 'Y').to_euler(); o.visible_camera = False
area((-.32, -.75, 1.75), 2.3, 1.5, 32, (1, .985, .96))
area((-1.9, -.7, .35), .5, 1.8, 7)
area((1.8, -.3, .4), .6, 1.8, 5, (.94, .97, 1))
area((0, 1.9, 1.1), 2.4, .7, 11)
pm = bpy.data.meshes.new('floor'); k = 9*S; z = float(L[2])-(.0 if kind != 'max' else .02*S); pm.from_pydata([(C.x-k, C.y-k, z), (C.x+k, C.y-k, z), (C.x+k, C.y+k, z), (C.x-k, C.y+k, z)], [], [(0, 1, 2, 3)])
fl = bpy.data.objects.new('floor', pm); sc.collection.objects.link(fl); fl.is_shadow_catcher = True

cd = bpy.data.cameras.new('c'); cam = bpy.data.objects.new('c', cd); sc.collection.objects.link(cam); sc.camera = cam
el = math.radians({'a4': 15, 'p3': 15, 'a2': 9, 'max': 7}[kind]); d = Vector((0, -math.cos(el), math.sin(el)))
cd.lens = 90; cd.clip_start = S/100; cd.clip_end = S*100
half = math.tan(cd.angle/2); zoom = {'a4': 1.30, 'p3': 1.42, 'a2': 1.24, 'max': 1.30}[kind]
aim = C+Vector((0, 0, {'a4': -.01, 'p3': -.015, 'a2': -.02, 'max': -.005}[kind]*S))
cam.location = aim+d*(S*zoom/2/half); cam.rotation_euler = (-d).to_track_quat('-Z', 'Y').to_euler()
sc.render.engine = 'CYCLES'; cy = sc.cycles; cy.samples = 18; cy.use_adaptive_sampling = True; cy.adaptive_threshold = .02; cy.use_denoising = True; cy.max_bounces = 4; cy.seed = 3
sc.render.film_transparent = True; sc.render.resolution_x = 720; sc.render.resolution_y = 450
sc.view_settings.view_transform = 'Standard'; sc.view_settings.look = 'None'; sc.view_settings.exposure = 0
sc.render.image_settings.file_format = 'PNG'; sc.render.image_settings.color_mode = 'RGBA'
sc.render.use_persistent_data = True
os.makedirs(out, exist_ok=True)
for i in (only or ([0] if kind == 'max' else range(N))):
    pose(i); cy.samples = 64 if i == N-1 or kind == 'max' else 8; sc.render.filepath = os.path.join(out, f'{i:02d}.png'); bpy.ops.render.render(write_still=True)
