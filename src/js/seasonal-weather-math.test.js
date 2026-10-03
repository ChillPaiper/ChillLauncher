import test from 'node:test';
import assert from 'node:assert/strict';
import { edgeOpacity, landingOpacity } from './seasonal-weather-math.js';

test('particles reach zero alpha before leaving any scene edge and never flash outside', () => {
  assert.equal(edgeOpacity(500, 400, 1000, 800), 1);
  for (const [x, y] of [[0, 400], [-10, 400], [1000, 400], [1010, 400], [500, 0], [500, -20], [500, 800], [500, 820]]) {
    assert.equal(edgeOpacity(x, y, 1000, 800), 0);
  }
  let previous = 1;
  for (let y = 690; y <= 825; y++) {
    const alpha = edgeOpacity(500, y, 1000, 800);
    assert.ok(alpha >= 0 && alpha <= previous);
    previous = alpha;
  }
});

test('landed snow fades continuously to zero and stays invisible until recycled', () => {
  let previous = 1;
  for (let step = 0; step <= 160; step++) {
    const alpha = landingOpacity(step / 100);
    assert.ok(alpha >= 0 && alpha <= previous);
    previous = alpha;
  }
  assert.equal(landingOpacity(1.3), 0);
  assert.equal(landingOpacity(2), 0);
});
