const canvas = document.getElementById('void-canvas');
const context = canvas.getContext('2d');
let particles = [];

function resize() {
  const ratio = Math.min(window.devicePixelRatio || 1, 2);
  canvas.width = Math.round(innerWidth * ratio);
  canvas.height = Math.round(innerHeight * ratio);
  canvas.style.width = innerWidth + 'px';
  canvas.style.height = innerHeight + 'px';
  context.setTransform(ratio, 0, 0, ratio, 0, 0);
  const amount = Math.max(24, Math.min(80, Math.round(innerWidth / 28)));
  particles = Array.from({ length: amount }, () => ({
    x: Math.random() * innerWidth,
    y: Math.random() * innerHeight,
    size: Math.random() > .82 ? 3 : 2,
    speed: .04 + Math.random() * .14,
    alpha: .18 + Math.random() * .62
  }));
}

function draw() {
  context.clearRect(0, 0, innerWidth, innerHeight);
  for (const particle of particles) {
    particle.y -= particle.speed;
    if (particle.y < -4) {
      particle.y = innerHeight + 4;
      particle.x = Math.random() * innerWidth;
    }
    context.fillStyle = `rgba(232, 121, 249, ${particle.alpha})`;
    context.fillRect(Math.round(particle.x), Math.round(particle.y), particle.size, particle.size);
  }
  requestAnimationFrame(draw);
}

addEventListener('resize', resize, { passive: true });
resize();
draw();
