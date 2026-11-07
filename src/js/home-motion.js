// Home skin motion: short idle clips made in Blender (assets/home-animations.json, built and
// exported by design/anim/) and a head that follows the cursor. It draws only while something
// moves, so standing still costs nothing, even on integrated graphics.

const REST = {
  head: [0, 0, 0], body: [0, -6, 0], rightArm: [-5, -2, 0], leftArm: [5, -2, 0],
  rightLeg: [-1.9, -12, -0.1], leftLeg: [1.9, -12, -0.1],
};
const PARTS = Object.keys(REST);
// How far the head turns toward the cursor. The limits are reached softly, so a cursor far away
// (over the launch bar, say) does not wrench the head to its stop.
const MAX_YAW = 45 * Math.PI / 180;
const MAX_UP = 20 * Math.PI / 180;
const MAX_DOWN = 15 * Math.PI / 180;
const TWIST = 0.35;     // the torso's share of the head's turn; the arms ride along with it
const AHEAD = 28;       // skin pixels in front of the face where the gaze meets the cursor's ray
const NOTICE = 0.2;     // s: freezes for a moment when the cursor appears
const BLEND = 0.35;     // s: from the frozen pose into following
const IDLE = 3.5;       // s without movement before it stops watching
const HOLD = 0.5;       // s it keeps looking at the last point
const RETURN = 0.8;     // s back to the rest pose
const FOLLOW = 8;       // 1/s: how quickly the head catches up with the cursor
const DEFAULT_EVERY = 15; // s between chances of an idle clip; 0 turns idle clips, greeting and cursor tracking off
// Each clip's chance at a check (the owner's numbers); the remaining 10 % nothing plays.
// A clip that has played sits out until the others have played too, and its share goes to them.
const CHANCES = { look: 0.30, stare: 0.20, wave: 0.15, stretch: 0.15, doze: 0.10 };
const ANY = Object.values(CHANCES).reduce((sum, chance) => sum + chance, 0);

const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
const soft = (v, limit) => limit * Math.tanh(v / limit);
const smooth = x => x * x * (3 - 2 * x);
const easeOut = x => 1 - Math.pow(1 - x, 3);

export function createMotion(viewer, { canvas, manual = false, isVisible = () => true } = {}) {
  const skin = viewer.playerObject.skin;
  const V3 = skin.position.constructor;
  const Q = skin.quaternion.constructor;
  const qa = new Q(), qb = new Q(), va = new V3(), vb = new V3();
  const snap = Object.fromEntries(PARTS.map(name => [name, { p: new V3(), q: new Q() }]));
  const reduce = matchMedia('(prefers-reduced-motion: reduce)');
  const look = { yaw: 0, pitch: 0, roll: 0 };
  const goal = { yaw: 0, pitch: 0, roll: 0 };
  const from = { yaw: 0, pitch: 0, roll: 0 };
  let data = null;
  let clock = 0;
  let mode = 'rest';          // rest | clip | follow | return
  let clip = null, clipAt = 0, lastClip = '';
  const played = new Set();
  let pointer = null, movedAt = 0, noticedAt = 0, stillAt = 0, returnAt = 0, blending = false;
  let raf = 0, last = 0;
  let every = DEFAULT_EVERY, timer = 0, greeting = false;
  let locked = false;         // the greeting plays to its end; the cursor waits for it

  // skinview3d's resetJoints() leaves the head's x/z and the body's x where a clip put them, and
  // stretch and doze move the head forward. After a clip the cursor cut short, the head stayed
  // shifted, so every part's position is set back here.
  function resetPose() {
    skin.resetJoints();
    for (const name of PARTS) skin[name].position.fromArray(REST[name]);
  }

  function applyClip(c, t) {
    resetPose();
    const f = Math.min(t * data.fps, c.frames - 1);
    const i = Math.floor(f), j = Math.min(i + 1, c.frames - 1), a = f - i;
    for (const name in c.parts) {
      const track = c.parts[name], part = skin[name];
      if (track.q) part.quaternion.slerpQuaternions(qa.fromArray(track.q, i * 4), qb.fromArray(track.q, j * 4), a);
      if (track.p) part.position.lerpVectors(va.fromArray(track.p, i * 3), vb.fromArray(track.p, j * 3), a);
    }
  }

  // The torso turns with a share of the head's angle; the arms ride along with it.
  function applyLook(l) {
    resetPose();
    const twist = l.yaw * TWIST, c = Math.cos(twist), s = Math.sin(twist);
    skin.body.rotation.y = twist;
    for (const name of ['rightArm', 'leftArm']) {
      const [x, y, z] = REST[name];
      skin[name].position.set(x * c + z * s, y, z * c - x * s);
      skin[name].rotation.y = twist;
    }
    skin.head.rotation.set(l.pitch, l.yaw, l.roll, 'YXZ');
  }

  // Where the head should look: the point on the cursor's ray a little in front of the face.
  function aim(x, y) {
    const rect = canvas.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    const camera = viewer.camera;
    camera.updateMatrixWorld();
    skin.updateWorldMatrix(true, false);
    const origin = camera.getWorldPosition(new V3());
    const ray = new V3((x - rect.left) / rect.width * 2 - 1, 1 - (y - rect.top) / rect.height * 2, 0.5)
      .unproject(camera).sub(origin).normalize();
    const face = skin.localToWorld(new V3(0, 4, 0));
    const point = skin.worldToLocal(origin.clone().addScaledVector(ray, face.distanceTo(origin) - AHEAD));
    point.y -= 4;
    goal.yaw = soft(Math.atan2(point.x, point.z), MAX_YAW);
    const pitch = Math.atan2(-point.y, Math.hypot(point.x, point.z));   // positive looks down
    goal.pitch = soft(pitch, pitch > 0 ? MAX_DOWN : MAX_UP);
    goal.roll = clamp(-0.1 * goal.yaw, -0.07, 0.07);
  }

  function snapshot() {
    for (const name of PARTS) {
      snap[name].p.copy(skin[name].position);
      snap[name].q.copy(skin[name].quaternion);
    }
  }

  function mixSnapshot(w) {
    for (const name of PARTS) {
      const part = skin[name];
      qa.copy(part.quaternion);
      part.quaternion.copy(snap[name].q).slerp(qa, w);
      part.position.lerpVectors(snap[name].p, part.position, w);
    }
  }

  function startFollowing() {
    if (mode === 'clip') {
      snapshot();
      blending = true;
      clip = null;
      look.yaw = look.pitch = look.roll = 0;
    } else {
      blending = false;
    }
    if (mode !== 'return') noticedAt = clock;
    mode = 'follow';
    stillAt = 0;
  }

  function step(dt) {
    clock += dt;
    if (mode === 'clip') {
      const t = clock - clipAt;
      if (t >= clip.duration) {
        mode = 'rest';
        clip = null;
        locked = false;
        resetPose();
        // The cursor moved during the greeting: start watching it now. Otherwise a greeting that
        // waited for this clip plays next.
        if (pointer && clock - movedAt < IDLE && isVisible()) startFollowing();
        else tryGreet();
      } else {
        applyClip(clip, t);
      }
    } else if (mode === 'follow') {
      const watching = pointer && clock - movedAt < IDLE && isVisible();
      if (watching) {
        stillAt = 0;
        if (clock - noticedAt >= NOTICE) aim(pointer.x, pointer.y);
        else Object.assign(goal, look);
      } else {
        stillAt ||= clock;
        Object.assign(goal, look);
        if (clock - stillAt >= HOLD) {
          mode = 'return';
          returnAt = clock;
          Object.assign(from, look);
        }
      }
      const k = 1 - Math.exp(-FOLLOW * dt);
      for (const axis in look) look[axis] += (goal[axis] - look[axis]) * k;
      applyLook(look);
      if (blending) {
        const w = smooth(clamp((clock - noticedAt - NOTICE) / BLEND, 0, 1));
        if (w >= 1) blending = false;
        else mixSnapshot(w);
      }
    }
    if (mode === 'return') {
      const u = (clock - returnAt) / RETURN;
      if (u >= 1) {
        mode = 'rest';
        look.yaw = look.pitch = look.roll = 0;
        resetPose();
        tryGreet();
      } else {
        const keep = 1 - easeOut(u);
        for (const axis in look) look[axis] = from[axis] * keep;
        applyLook(look);
      }
    }
    // While the player turns the model, skinview3d's own loop draws.
    if (viewer.renderPaused) viewer.render();
  }

  function frame(now) {
    raf = 0;
    const dt = Math.min(0.05, (now - last) / 1000);
    last = now;
    step(dt);
    // A clip started inside step() has already asked for the next frame.
    if (mode !== 'rest' && !raf) raf = requestAnimationFrame(frame);
  }

  function wake() {
    if (manual || raf) return;
    last = performance.now();
    raf = requestAnimationFrame(frame);
  }

  function play(name, greetingClip = false) {
    if (!data || mode !== 'rest') return false;
    const found = data.clips.find(c => c.name === name);
    if (!found) return false;
    clip = found;
    clipAt = clock;
    lastClip = name;
    locked = greetingClip;
    mode = 'clip';
    wake();
    return true;
  }

  function pointerAt(x, y) {
    if (!every || reduce.matches || !isVisible()) return;
    pointer = { x, y };
    movedAt = clock;
    if (locked) return;
    if (mode !== 'follow') startFollowing();
    wake();
  }

  function pointerLeave() {
    pointer = null;
  }

  window.addEventListener('pointermove', event => { if (event.pointerType === 'mouse') pointerAt(event.clientX, event.clientY); });
  document.documentElement.addEventListener('pointerleave', pointerLeave);
  window.addEventListener('blur', pointerLeave);
  function pick() {
    let left = data.clips.filter(c => CHANCES[c.name] && !played.has(c.name));
    if (!left.length) {
      played.clear();
      left = data.clips.filter(c => CHANCES[c.name] && c.name !== lastClip);
    }
    const total = left.reduce((sum, c) => sum + CHANCES[c.name], 0);
    let roll = Math.random() * total;
    return left.find(c => (roll -= CHANCES[c.name]) < 0) || left.at(-1);
  }

  // Plays the wave once, as soon as it can: the skin is shown, the clips are loaded and the
  // model is at rest (a cursor being watched first goes back).
  function tryGreet() {
    if (!greeting || !every || !data || mode !== 'rest' || reduce.matches || !isVisible()) return false;
    if (!play('wave', true)) return false;
    greeting = false;
    return true;
  }

  function check() {
    if (!data || mode !== 'rest' || document.hidden || reduce.matches || !isVisible()) return;
    if (tryGreet() || Math.random() >= ANY) return;
    const next = pick();
    if (next && play(next.name)) played.add(next.name);
  }

  // Seconds between chances of an idle clip; 0 turns idle clips, the greeting and cursor tracking off.
  function configure(seconds) {
    every = seconds;
    clearInterval(timer);
    timer = 0;
    if (!every) {
      greeting = false;
      pointerLeave();
    } else if (!manual) {
      timer = setInterval(check, every * 1000);
    }
  }

  return {
    load(json) { data = json; tryGreet(); },
    get ready() { return !!data; },
    configure,
    greet() { greeting = true; tryGreet(); },
    play,
    step,
    pointerAt,
    pointerLeave,
    get mode() { return mode; },
  };
}
