// The home picture from Оформление: the user's own image under the home stage, blurred by the
// chosen amount. The blur is drawn once into a bitmap: a CSS blur filter on a layer this large is
// redrawn on every frame the skin moves, which integrated graphics feel. Home then shows a plain
// image and costs nothing extra.

// Looked up on use, so the module also loads where there is no page (the unit tests).
const layer = () => document.getElementById('home-picture');
// The bitmap is at most this wide; `background-size: cover` scales it to the window.
const WORK_WIDTH = 1920;
// Blur 100 % is a radius of 3 % of the picture's width.
const MAX_RADIUS = 0.03;

let source = null;      // the decoded picture
let sourceUrl = null;   // its object URL
let shownUrl = null;    // what home shows: sourceUrl or a blurred copy
let blur = 0;
let loads = 0;
let busy = false;
let pending = false;

// The blur filter of a 2D canvas is missing in some engines (older WebKitGTK).
function canvasFilter(ctx) {
  ctx.filter = 'blur(1px)';
  const works = ctx.filter === 'blur(1px)';
  ctx.filter = 'none';
  return works;
}

async function draw(image, amount) {
  const scale = Math.min(1, WORK_WIDTH / image.naturalWidth);
  const width = Math.max(1, Math.round(image.naturalWidth * scale));
  const height = Math.max(1, Math.round(image.naturalHeight * scale));
  const radius = (amount / 100) * MAX_RADIUS * width;
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext('2d');
  // Drawn a little larger than the canvas, so the blur takes picture at the edges, not transparency.
  const pad = radius * 2;
  if (canvasFilter(ctx)) {
    ctx.filter = `blur(${radius}px)`;
    ctx.drawImage(image, -pad, -pad, width + pad * 2, height + pad * 2);
  } else {
    // Without the filter: shrink the picture and stretch it back, which softens it about as much.
    const small = document.createElement('canvas');
    small.width = Math.max(1, Math.round(width / (1 + radius / 2)));
    small.height = Math.max(1, Math.round(height / (1 + radius / 2)));
    const smallCtx = small.getContext('2d');
    smallCtx.imageSmoothingQuality = 'high';
    smallCtx.drawImage(image, 0, 0, small.width, small.height);
    ctx.imageSmoothingQuality = 'high';
    ctx.drawImage(small, -pad, -pad, width + pad * 2, height + pad * 2);
  }
  const blob = await new Promise(resolve => canvas.toBlob(resolve, 'image/webp', 0.92));
  return blob ? URL.createObjectURL(blob) : canvas.toDataURL('image/png');
}

function show(url) {
  const previous = shownUrl;
  shownUrl = url;
  layer().style.backgroundImage = url ? `url("${url}")` : '';
  layer().classList.toggle('is-shown', Boolean(url));
  if (previous && previous !== url && previous !== sourceUrl) URL.revokeObjectURL(previous);
}

// Redraws with the latest picture and blur; calls that come in meanwhile collapse into one.
async function render() {
  if (busy) { pending = true; return; }
  busy = true;
  try {
    do {
      pending = false;
      const image = source;
      if (!image) { show(null); continue; }
      const url = blur > 0 ? await draw(image, blur) : sourceUrl;
      if (image === source) show(url);
      else if (url !== sourceUrl) URL.revokeObjectURL(url);
    } while (pending);
  } finally {
    busy = false;
  }
}

/** Shows a picture (a Blob) under home, or takes it away with null. */
export async function setHomePicture(blob, amount = blur) {
  if (!layer()) return;
  blur = amount;
  const ticket = ++loads;
  let image = null;
  let url = null;
  if (blob) {
    url = URL.createObjectURL(blob);
    image = new Image();
    image.src = url;
    try {
      await image.decode();
    } catch (error) {
      URL.revokeObjectURL(url);
      throw error;
    }
    if (ticket !== loads) { URL.revokeObjectURL(url); return; }
  }
  const old = sourceUrl;
  source = image;
  sourceUrl = url;
  if (old && old !== shownUrl) URL.revokeObjectURL(old);
  await render();
}

/** Changes the blur, 0–100. */
export function setHomePictureBlur(amount) {
  blur = amount;
  if (source) render();
}
