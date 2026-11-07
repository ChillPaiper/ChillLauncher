// The home picture from Оформление: the user's own image under the home stage, blurred by the
// chosen amount. The blur is drawn once into a bitmap: a CSS blur filter on a layer this large is
// redrawn on every frame the skin moves, which integrated graphics feel. Home then shows a plain
// image and costs nothing extra.
//
// How the picture meets the window (FITS): 'cover' fills it and may cut the edges off,
// 'contain' shows all of it over a strongly blurred, slightly darker copy that fills the rest,
// 'stretch' fills it and changes the proportions.

// Looked up on use, so the module also loads where there is no page (the unit tests).
const layer = () => document.getElementById('home-picture');
// The bitmap is at most this wide; the layer's background-size scales it to the window.
const WORK_WIDTH = 1920;
// Blur 100 % is a radius of 3 % of the picture's width.
const MAX_RADIUS = 0.03;
// The fill behind a whole picture: small (it is all blur anyway), very soft and a little darker.
const BACKDROP = { width: 480, radius: 0.08, dim: 0.25 };
export const FITS = ['cover', 'contain', 'stretch'];

let source = null;      // the decoded picture
let sourceUrl = null;   // its object URL
let shownUrl = null;    // what home shows: sourceUrl or a blurred copy
let backdrop = null;    // { image, url }: the fill for 'contain'
let shownFill = null;
let blur = 0;
let fit = 'cover';
let loads = 0;
let busy = false;
let pending = false;

const revoke = url => { if (url?.startsWith('blob:')) URL.revokeObjectURL(url); };

// The blur filter of a 2D canvas is missing in some engines (older WebKitGTK).
function canvasFilter(ctx) {
  ctx.filter = 'blur(1px)';
  const works = ctx.filter === 'blur(1px)';
  ctx.filter = 'none';
  return works;
}

async function draw(image, amount, { maxWidth = WORK_WIDTH, maxRadius = MAX_RADIUS, dim = 0 } = {}) {
  const scale = Math.min(1, maxWidth / image.naturalWidth);
  const width = Math.max(1, Math.round(image.naturalWidth * scale));
  const height = Math.max(1, Math.round(image.naturalHeight * scale));
  const radius = (amount / 100) * maxRadius * width;
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext('2d');
  // Drawn a little larger than the canvas, so the blur takes picture at the edges, not transparency.
  const pad = radius * 2;
  if (canvasFilter(ctx)) {
    ctx.filter = `blur(${radius}px)`;
    ctx.drawImage(image, -pad, -pad, width + pad * 2, height + pad * 2);
    ctx.filter = 'none';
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
  if (dim) {
    ctx.fillStyle = `rgba(0, 0, 0, ${dim})`;
    ctx.fillRect(0, 0, width, height);
  }
  const blob = await new Promise(resolve => canvas.toBlob(resolve, 'image/webp', 0.92));
  return blob ? URL.createObjectURL(blob) : canvas.toDataURL('image/png');
}

async function backdropFor(image) {
  if (backdrop?.image === image) return backdrop.url;
  const url = await draw(image, 100, { maxWidth: BACKDROP.width, maxRadius: BACKDROP.radius, dim: BACKDROP.dim });
  if (backdrop && backdrop.url !== shownFill) revoke(backdrop.url);
  backdrop = { image, url };
  return url;
}

function show(url, fillUrl) {
  const previous = shownUrl;
  const previousFill = shownFill;
  const fill = url && fit === 'contain' ? fillUrl : null;
  shownUrl = url;
  shownFill = fill;
  const style = layer().style;
  style.backgroundImage = url ? [url, fill].filter(Boolean).map(u => `url("${u}")`).join(', ') : '';
  style.backgroundSize = fill ? 'contain, cover' : fit === 'stretch' ? '100% 100%' : 'cover';
  layer().classList.toggle('is-shown', Boolean(url));
  if (previous && previous !== url && previous !== sourceUrl) revoke(previous);
  if (previousFill && previousFill !== fill && previousFill !== backdrop?.url) revoke(previousFill);
}

// Redraws with the latest picture, blur and fit; calls that come in meanwhile collapse into one.
async function render() {
  if (busy) { pending = true; return; }
  busy = true;
  try {
    do {
      pending = false;
      const image = source;
      if (!image) { show(null, null); continue; }
      const url = blur > 0 ? await draw(image, blur) : sourceUrl;
      const fillUrl = fit === 'contain' ? await backdropFor(image) : null;
      if (image === source) show(url, fillUrl);
      else if (url !== sourceUrl) revoke(url);
    } while (pending);
  } finally {
    busy = false;
  }
}

/** Shows a picture (a Blob) under home, or takes it away with null. */
export async function setHomePicture(blob, settings = {}) {
  if (!layer()) return;
  if (settings.blur !== undefined) blur = settings.blur;
  if (settings.fit !== undefined) fit = FITS.includes(settings.fit) ? settings.fit : 'cover';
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

/** Changes how the picture meets the window: one of FITS. */
export function setHomePictureFit(value) {
  fit = FITS.includes(value) ? value : 'cover';
  if (source) render();
}
