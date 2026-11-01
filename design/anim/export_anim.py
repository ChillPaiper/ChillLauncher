"""Exports every Action of ChillSkinRig as skinview3d part poses for the launcher's home screen.

Run: blender -b home-animations.blend --python export_anim.py -- <out.json> [fps]
Each clip stores, per frame, the position (skin pixels) and quaternion (x, y, z, w) of the six
skinview3d parts in skin space. A part that never leaves its rest pose is left out.
"""
import json
import math
import sys

import bpy
from mathutils import Matrix

args = sys.argv[sys.argv.index('--') + 1:]
OUT = args[0]
FPS = int(args[1]) if len(args) > 1 else 30

rig = bpy.data.objects['ChillSkinRig']
scene = bpy.context.scene
source_fps = scene.render.fps / scene.render.fps_base
# Blender (metres, z up, facing -y, feet at 0) to skinview3d skin space (pixels, y up, facing +z, neck at 0).
S = Matrix.Translation((0, -24, 0)) @ Matrix(((1, 0, 0, 0), (0, 0, 1, 0), (0, -1, 0, 0), (0, 0, 0, 1))) @ Matrix.Scale(16, 4)
S_inv = S.inverted()
PARTS = {  # skinview3d part: rig bone, rest position of the part's group
    'head': ('head', (0, 0, 0)),
    'body': ('torso', (0, -6, 0)),
    'rightArm': ('arm.R', (-5, -2, 0)),
    'leftArm': ('arm.L', (5, -2, 0)),
    'rightLeg': ('leg.R', (-1.9, -12, -0.1)),
    'leftLeg': ('leg.L', (1.9, -12, -0.1)),
}

clips = []
ad = rig.animation_data
for action in sorted(bpy.data.actions, key=lambda a: a.name):
    if action.name.startswith('_'):
        continue
    ad.action = action
    if hasattr(ad, 'action_slot') and len(action.slots):
        ad.action_slot = action.slots[0]
    for pb in rig.pose.bones:
        pb.location = (0, 0, 0)
        pb.rotation_quaternion = (1, 0, 0, 0)
        pb.rotation_euler = (0, 0, 0)
        pb.scale = (1, 1, 1)
    start, end = action.frame_range
    duration = (end - start) / source_fps
    frames = round(duration * FPS) + 1
    tracks = {part: {'p': [], 'q': []} for part in PARTS}
    previous = {}
    for i in range(frames):
        at = start + i / FPS * source_fps
        scene.frame_set(int(math.floor(at)), subframe=at % 1)
        for part, (bone, joint) in PARTS.items():
            pb = rig.pose.bones[bone]
            deform = pb.matrix @ pb.bone.matrix_local.inverted()
            pose = S @ deform @ S_inv @ Matrix.Translation(joint)
            q = pose.to_quaternion()
            if part in previous and previous[part].dot(q) < 0:
                q.negate()
            previous[part] = q.copy()
            tracks[part]['p'] += [round(v, 3) for v in pose.to_translation()]
            tracks[part]['q'] += [round(q.x, 5), round(q.y, 5), round(q.z, 5), round(q.w, 5)]
    parts = {}
    for part, track in tracks.items():
        rest = PARTS[part][1]
        moved = {}
        if any(abs(v - rest[i % 3]) > 1e-3 for i, v in enumerate(track['p'])):
            moved['p'] = track['p']
        if any(abs(v - (1 if i % 4 == 3 else 0)) > 1e-5 for i, v in enumerate(track['q'])):
            moved['q'] = track['q']
        if moved:
            parts[part] = moved
    clips.append({'name': action.name, 'title': action.get('title', action.name), 'duration': round(duration, 4), 'frames': frames, 'parts': parts})

with open(OUT, 'w', encoding='utf-8') as file:
    json.dump({'version': 1, 'fps': FPS, 'clips': clips}, file, ensure_ascii=False, separators=(',', ':'))
print('exported', OUT, [(c['name'], c['frames'], sorted(c['parts'])) for c in clips])
