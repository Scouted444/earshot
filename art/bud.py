"""One AirPods Pro bud on its own, for the app icon and the tray glyph.
python bud.py <AirPods Pro 3.glb> <out dir> [az,el,roll ...]"""
import bpy, sys, math, os
from mathutils import Vector, Matrix
src, out = sys.argv[1:3]; views = sys.argv[3:] or ['35,8,0']
bpy.ops.wm.read_factory_settings(use_empty=True); bpy.ops.import_scene.gltf(filepath=src)
sc = bpy.context.scene; bpy.context.view_layer.update(); keep = []
for o in [o for o in sc.objects if o.type == 'MESH']:
    b = [o.matrix_world @ Vector(c) for c in o.bound_box]; z = min(v.z for v in b); x = sum(v.x for v in b)/8
    if z > .0078 and x > 0: keep.append(o)
    else: bpy.data.objects.remove(o)
P = [o.matrix_world @ Vector(c) for o in keep for c in o.bound_box]
L = Vector([min(p[i] for p in P) for i in range(3)]); H = Vector([max(p[i] for p in P) for i in range(3)]); C = (L+H)/2; S = (H-L).length
for m in bpy.data.materials:
    if not m.node_tree: continue
    for b in m.node_tree.nodes:
        if b.type == 'BSDF_PRINCIPLED' and not b.inputs['Base Color'].is_linked:
            v = list(b.inputs['Base Color'].default_value)
            if min(v[:3]) > .7: b.inputs['Base Color'].default_value = (.82, .82, .83, 1); b.inputs['Roughness'].default_value = .2
w = bpy.data.worlds.new('w'); sc.world = w
if w.node_tree is None: w.use_nodes = True
w.node_tree.nodes['Background'].inputs[0].default_value = (.9, .94, 1, 1); w.node_tree.nodes['Background'].inputs[1].default_value = .30
cd = bpy.data.cameras.new('c'); cam = bpy.data.objects.new('c', cd); sc.collection.objects.link(cam); sc.camera = cam; cd.lens = 100; cd.clip_start = S/100; cd.clip_end = S*100
rig = []
def area(d, sx, sy, e):
    l = bpy.data.lights.new('a', 'AREA'); l.shape = 'RECTANGLE'; l.size = sx*S; l.size_y = sy*S; l.energy = e*S*S
    o = bpy.data.objects.new('a', l); sc.collection.objects.link(o); o.visible_camera = False; rig.append((o, Vector(d)))
area((-.7, .9, 1.1), 1.4, 1.2, 20); area((1.6, .2, .3), .4, 1.6, 9); area((-1.5, -.6, -.2), .4, 1.4, 5); area((.2, 1.2, -1.4), 1.6, .8, 12)
sc.render.engine = 'CYCLES'; sc.cycles.samples = 96; sc.cycles.use_denoising = True; sc.render.film_transparent = True
sc.render.resolution_x = sc.render.resolution_y = int(os.environ.get('SIZE', 640)); sc.view_settings.view_transform = 'Standard'
for i, v in enumerate(views):
    az, el, roll = [math.radians(float(q)) for q in v.split(',')]
    d = Vector((math.sin(az)*math.cos(el), -math.cos(az)*math.cos(el), math.sin(el)))
    q = (-d).to_track_quat('-Z', 'Y').to_matrix().to_4x4() @ Matrix.Rotation(roll, 4, 'Z')
    cam.matrix_world = Matrix.Translation(C+d*S*3.6) @ q
    for o, p in rig: # lights follow the camera
        o.location = C+(q.to_3x3() @ p)*S; o.rotation_euler = (C-o.location).to_track_quat('-Z', 'Y').to_euler()
    sc.render.filepath = os.path.join(out, f'bud{i}.png'); bpy.ops.render.render(write_still=True)
