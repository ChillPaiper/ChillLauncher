"""Home-screen skin rig and idle clips for ChillLauncher.

Builds an armature with skinview3d's joints (1 skin pixel = 1/16 m, feet on the floor,
facing -Y) and one Action per idle clip from the owner's storyboard.
The meshes are plain boxes; the real skin is put on only in the launcher.
Classic and slim models share the joints, so one clip fits both (slim arms are in a hidden collection).

Run:    blender -b --factory-startup --python build_rig.py -- <out.blend>
Export: blender -b <out.blend> --python export_anim.py -- <out.json>
"""
import math
import sys

import bmesh
import bpy
from mathutils import Matrix, Vector

OUT = sys.argv[sys.argv.index('--') + 1]
PX = 1 / 16
FPS = 60


def P(x, y, z):
    """skinview3d skin space (pixels, y up, facing +z, neck at 0) to Blender metres."""
    return Vector((x * PX, -z * PX, (y + 24) * PX))


bpy.ops.wm.read_factory_settings(use_empty=True)
scene = bpy.context.scene
scene.render.fps = FPS

# ── Armature ────────────────────────────────────────────────
arm = bpy.data.armatures.new('ChillSkinRig')
rig = bpy.data.objects.new('ChillSkinRig', arm)
scene.collection.objects.link(rig)
bpy.context.view_layer.objects.active = rig
rig.select_set(True)
rig.show_in_front = True

BONES = [  # name, head, tail, parent
    ('root', P(0, -24, 0), P(0, -24, 4), None),
    ('torso', P(0, -12, 0), P(0, 0, 0), 'root'),    # waist to neck: leans, twists, breathes
    ('head', P(0, 0, 0), P(0, 8, 0), 'torso'),
    ('arm.R', P(-5, -2, 0), P(-6, -12, 0), 'torso'),
    ('arm.L', P(5, -2, 0), P(6, -12, 0), 'torso'),
    ('leg.R', P(-1.9, -12, -0.1), P(-1.9, -24, -0.1), 'root'),
    ('leg.L', P(1.9, -12, -0.1), P(1.9, -24, -0.1), 'root'),
]
bpy.ops.object.mode_set(mode='EDIT')
for name, head, tail, parent in BONES:
    bone = arm.edit_bones.new(name)
    bone.head, bone.tail, bone.roll = head, tail, 0
    if parent:
        bone.parent = arm.edit_bones[parent]
bpy.ops.object.mode_set(mode='OBJECT')

# ── Plain box body ──────────────────────────────────────────
def material(name, rgb):
    mat = bpy.data.materials.new(name)
    mat.diffuse_color = (*rgb, 1)
    try:
        mat.node_tree.nodes['Principled BSDF'].inputs['Base Color'].default_value = (*rgb, 1)
    except (AttributeError, KeyError, TypeError):
        pass
    return mat


def collection(name, hidden=False):
    coll = bpy.data.collections.new(name)
    scene.collection.children.link(coll)
    coll.hide_viewport = coll.hide_render = hidden
    return coll


def box(name, bone, size, center, mat, coll):
    w, h, d = size
    cx, cy, cz = center
    mesh = bpy.data.meshes.new(name)
    verts = [P(cx + sx * w / 2, cy + sy * h / 2, cz + sz * d / 2) for sx in (-1, 1) for sy in (-1, 1) for sz in (-1, 1)]
    faces = [(0, 1, 3, 2), (4, 6, 7, 5), (0, 4, 5, 1), (2, 3, 7, 6), (0, 2, 6, 4), (1, 5, 7, 3)]
    mesh.from_pydata(verts, [], faces)
    bm = bmesh.new()
    bm.from_mesh(mesh)
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bm.to_mesh(mesh)
    bm.free()
    mesh.materials.append(mat)
    obj = bpy.data.objects.new(name, mesh)
    coll.objects.link(obj)
    obj.parent = rig
    obj.vertex_groups.new(name=bone).add(range(8), 1.0, 'REPLACE')
    obj.modifiers.new('Armature', 'ARMATURE').object = rig
    return obj


SKIN, SHIRT, PANTS, EYES = (0.78, 0.56, 0.42), (0.05, 0.55, 0.6), (0.22, 0.22, 0.55), (0.12, 0.1, 0.2)
skin, shirt, pants, eyes = (material(n, c) for n, c in (('Skin', SKIN), ('Shirt', SHIRT), ('Pants', PANTS), ('Eyes', EYES)))
body = collection('Body')
classic = collection('Classic arms')
slim = collection('Slim arms', hidden=True)
box('Head', 'head', (8, 8, 8), (0, 4, 0), skin, body)
box('Eye.R', 'head', (2, 1, 0.3), (-2, 3.5, 4.1), eyes, body)
box('Eye.L', 'head', (2, 1, 0.3), (2, 3.5, 4.1), eyes, body)
box('Body', 'torso', (8, 12, 4), (0, -6, 0), shirt, body)
box('Leg.R', 'leg.R', (4, 12, 4), (-1.9, -18, -0.1), pants, body)
box('Leg.L', 'leg.L', (4, 12, 4), (1.9, -18, -0.1), pants, body)
box('Arm.R', 'arm.R', (4, 12, 4), (-6, -6, 0), skin, classic)
box('Arm.L', 'arm.L', (4, 12, 4), (6, -6, 0), skin, classic)
box('Arm.R slim', 'arm.R', (3, 12, 4), (-5.5, -6, 0), skin, slim)
box('Arm.L slim', 'arm.L', (3, 12, 4), (5.5, -6, 0), skin, slim)

floor = bpy.data.meshes.new('Floor')
floor.from_pydata([(-1.5, -1.5, 0), (1.5, -1.5, 0), (1.5, 1.5, 0), (-1.5, 1.5, 0)], [], [(0, 1, 2, 3)])
floor.materials.append(material('Floor', (0.3, 0.3, 0.32)))
scene.collection.objects.link(bpy.data.objects.new('Floor', floor))

# Camera roughly like the launcher's home view: the stand turns the model 0.5 rad away.
cam = bpy.data.objects.new('Launcher view', bpy.data.cameras.new('Launcher view'))
scene.collection.objects.link(cam)
cam.data.sensor_fit = 'VERTICAL'
cam.data.angle_y = math.radians(38)
dist = 4.6
cam.location = (dist * math.sin(0.5), -dist * math.cos(0.5), 1.0)
direction = Vector((0, 0, 1.0)) - cam.location
cam.rotation_euler = direction.to_track_quat('-Z', 'Y').to_euler()
scene.camera = cam

# ── Clips ───────────────────────────────────────────────────
# Keys are in the character's terms, relative to the parent bone, in degrees and skin pixels:
# yaw turns toward the character's left, pitch tips the top forward (head looks down,
# a hanging arm swings back), roll tips the top toward the character's left (a hanging right
# arm lifts outward); up/fwd/side move the bone (side = toward the character's left).
D = math.radians


def delta(yaw=0, pitch=0, roll=0):
    return Matrix.Rotation(D(yaw), 3, 'Z') @ Matrix.Rotation(D(pitch), 3, 'X') @ Matrix.Rotation(D(roll), 3, 'Y')


def key(pb, t, yaw=0, pitch=0, roll=0, up=0, fwd=0, side=0):
    rest = pb.bone.matrix_local.to_3x3()
    basis = rest.inverted() @ delta(yaw, pitch, roll) @ rest
    pb.rotation_euler = basis.to_euler('XYZ', pb.rotation_euler)
    pb.location = rest.inverted() @ Vector((side * PX, -fwd * PX, up * PX))
    frame = round(t * FPS)
    pb.keyframe_insert('rotation_euler', frame=frame)
    pb.keyframe_insert('location', frame=frame)


R = {}  # rest
CLIPS = [
    ('look', 'Осматривается', 4.9, {
        'head': [(0, R), (0.8, dict(yaw=38)), (1.8, dict(yaw=38)), (2.4, dict(yaw=-38)), (3.4, dict(yaw=-38)), (4.2, R), (4.9, R)],
        # The torso only turns: the owner rejected the breathing bob and the weight dip at the end.
        'torso': [(0, R), (0.9, dict(yaw=8)), (1.8, dict(yaw=8)), (2.5, dict(yaw=-8)), (3.4, dict(yaw=-8)), (4.25, R), (4.9, R)],
        'arm.R': [(0, R), (0.9, dict(pitch=-4)), (1.8, dict(pitch=-4)), (2.5, dict(pitch=3)), (3.4, dict(pitch=3)), (4.25, R), (4.9, R)],
        'arm.L': [(0, R), (0.9, dict(pitch=3)), (1.8, dict(pitch=3)), (2.5, dict(pitch=-4)), (3.4, dict(pitch=-4)), (4.25, R), (4.9, R)],
    }),
    ('wave', 'Машет рукой', 2.4, {
        'arm.R': [(0, R), (0.45, dict(roll=150, pitch=12)), (0.6, dict(roll=150, pitch=12)), (0.75, dict(roll=163, pitch=12)),
                  (0.9, dict(roll=137, pitch=12)), (1.05, dict(roll=163, pitch=12)), (1.2, dict(roll=137, pitch=12)),
                  (1.35, dict(roll=150, pitch=12)), (1.85, R), (2.4, R)],
        'arm.L': [(0, R), (0.5, dict(roll=-3)), (1.4, dict(roll=-3)), (1.9, R), (2.4, R)],
        'head': [(0, R), (0.5, dict(yaw=24, roll=-5)), (1.4, dict(yaw=24, roll=-5)), (1.9, R), (2.4, R)],
        'torso': [(0, R), (0.5, dict(yaw=6)), (1.4, dict(yaw=6)), (1.9, R), (2.4, R)],
    }),
    ('stare', 'Засмотрелась', 11.9, {
        'head': [(0, R), (1.0, dict(yaw=-30, pitch=12)), (4.9, dict(yaw=-30, pitch=12)), (5.05, dict(yaw=-30, pitch=14)),
                 (5.35, dict(yaw=-30, pitch=12)), (10.5, dict(yaw=-30, pitch=12)), (10.6, dict(yaw=-28, pitch=8)), (11.4, R), (11.9, R)],
        'torso': [(0, R), (1.2, dict(yaw=-4))]
                 + [(t, dict(yaw=-4, up=0.15 if i % 2 == 0 else 0)) for i, t in enumerate((2.2, 3.2, 4.2, 5.2, 6.2, 7.2, 8.2, 9.2))]
                 + [(10.2, dict(yaw=-4, up=0.12)), (10.5, dict(yaw=-4)), (10.58, dict(yaw=-4, up=0.45)), (10.75, dict(yaw=-4)), (11.45, R), (11.9, R)],
        'arm.R': [(0, R)] + [(t, dict(roll=1.2) if i % 2 == 0 else R) for i, t in enumerate((2.2, 3.2, 4.2, 5.2, 6.2, 7.2, 8.2, 9.2))]
                 + [(10.5, R), (10.6, dict(roll=4)), (10.8, R), (11.9, R)],
        'arm.L': [(0, R)] + [(t, dict(roll=-1.2) if i % 2 == 0 else R) for i, t in enumerate((2.2, 3.2, 4.2, 5.2, 6.2, 7.2, 8.2, 9.2))]
                 + [(10.5, R), (10.6, dict(roll=-4)), (10.8, R), (11.9, R)],
    }),
    ('stretch', 'Разминка', 3.9, {
        'torso': [(0, R), (0.6, dict(up=0.2)), (1.2, dict(pitch=-13, up=0.3)), (2.0, dict(pitch=-15, up=0.3)), (2.2, dict(pitch=-15, up=0.3)),
                  (2.8, dict(pitch=5, up=-0.5)), (3.4, R), (3.9, R)],
        'head': [(0, R), (0.6, dict(pitch=-4)), (1.2, dict(pitch=-20)), (2.2, dict(pitch=-22)), (2.8, dict(pitch=6)), (3.4, R), (3.9, R)],
        'arm.R': [(0, R), (0.6, dict(pitch=12, roll=6, up=0.8)), (1.2, dict(pitch=30, roll=9, up=0.4)), (2.2, dict(pitch=32, roll=9, up=0.4)),
                  (2.8, dict(pitch=-3, up=-0.2)), (3.4, R), (3.9, R)],
        'arm.L': [(0, R), (0.6, dict(pitch=12, roll=-6, up=0.8)), (1.2, dict(pitch=30, roll=-9, up=0.4)), (2.2, dict(pitch=32, roll=-9, up=0.4)),
                  (2.8, dict(pitch=-3, up=-0.2)), (3.4, R), (3.9, R)],
    }),
    ('doze', 'Засыпает', 7.0, {
        'head': [(0, R), (1.0, R), (2.5, dict(pitch=9)), (4.0, dict(pitch=22)), (4.4, dict(pitch=25)), (4.55, dict(pitch=42)),
                 (4.7, dict(pitch=-6)), (4.85, dict(pitch=-3)), (5.05, dict(yaw=5, pitch=-2)), (5.2, dict(yaw=-5, pitch=-1)),
                 (5.35, dict(yaw=3)), (5.5, R), (7.0, R)],
        'torso': [(0, R), (2.5, R), (4.0, dict(pitch=3, up=-0.2)), (4.45, dict(pitch=4, up=-0.25)), (4.55, dict(pitch=9, up=-0.6)),
                  (4.7, dict(pitch=-2, up=0.15)), (5.0, R), (5.6, dict(up=0.35)), (6.4, R), (7.0, R)],
        'arm.R': [(0, R), (2.5, R), (4.0, dict(pitch=-2, up=-0.3)), (4.45, dict(pitch=-2, up=-0.3)), (4.55, dict(pitch=-7, up=-0.3)),
                  (4.7, dict(roll=14)), (5.0, dict(roll=4)), (5.5, dict(up=-0.2)), (6.4, R), (7.0, R)],
        'arm.L': [(0, R), (2.5, R), (4.0, dict(pitch=-2, up=-0.3)), (4.45, dict(pitch=-2, up=-0.3)), (4.55, dict(pitch=-7, up=-0.3)),
                  (4.7, dict(roll=-14)), (5.0, dict(roll=-4)), (5.5, dict(up=-0.2)), (6.4, R), (7.0, R)],
    }),
]

rig.animation_data_create()
for pb in rig.pose.bones:
    pb.rotation_mode = 'XYZ'
for name, title, length, tracks in CLIPS:
    for pb in rig.pose.bones:
        pb.rotation_euler = (0, 0, 0)
        pb.location = (0, 0, 0)
    action = bpy.data.actions.new(name)
    action.use_fake_user = True
    action['title'] = title
    rig.animation_data.action = action
    for bone, keys in tracks.items():
        pb = rig.pose.bones[bone]
        for t, values in keys:
            key(pb, t, **values)
    action.use_frame_range = True
    action.frame_start, action.frame_end = 0, round(length * FPS)

first = bpy.data.actions[CLIPS[0][0]]
rig.animation_data.action = first
scene.frame_start, scene.frame_end = 0, int(first.frame_end)
bpy.ops.wm.save_as_mainfile(filepath=OUT)
print('saved', OUT, [a.name for a in bpy.data.actions])
