{
  // The cliff from the launcher. Lichen grows where you point, and one patch spreads when the page opens.
  const canvas = document.querySelector('#cliff'), hero = canvas.parentElement, pen = canvas.getContext('2d');
  const still = matchMedia('(prefers-reduced-motion: reduce)');
  const noise = (x, y, k) => { const v = Math.sin(x * 127.1 + y * 311.7 + k * 74.7) * 43758.5453; return v - Math.floor(v); };
  const mix = (a, b, t) => `rgb(${a.map((v, i) => Math.round(v + (b[i] - v) * Math.min(1, Math.max(0, t)))).join()})`;
  const far = [78, 99, 111], near = [30, 38, 44], light = [101, 121, 132], dark = [47, 59, 67], lichen = [236, 244, 168], shade = [150, 165, 58];
  let columns = [], width = 0, height = 0, radius = 0, spread = still.matches ? .3 : 0, pointer = null, running = false;

  const build = () => {
    const box = hero.getBoundingClientRect(), ratio = Math.min(devicePixelRatio || 1, 2);
    width = box.width; height = box.height; radius = width < 600 ? 25 : 38;
    canvas.width = width * ratio; canvas.height = height * ratio; pen.setTransform(ratio, 0, 0, ratio, 0, 0);
    const step = radius * Math.sqrt(3), rows = 8, tall = width < 700 ? 90 : width * .2, old = columns;
    columns = [];
    for (let row = 0; row < rows; row++) for (let i = -1; i * step < width + step; i++) {
      const x = i * step + (row % 2 ? step / 2 : 0), across = Math.min(1, Math.max(0, x / width));
      // High at both sides and low in the middle, so the launcher window stands in a gap.
      const rise = tall * (.3 + .95 * Math.abs(across * 2 - 1) ** 1.5) + noise(i, row, 1) * radius * 1.3;
      const y = height - rise + row * radius * .56;
      columns.push({ x, y, across, depth: row / (rows - 1), tone: noise(i, row, 2), grown: old[columns.length]?.grown ?? 0 });
    }
  };

  const corner = (c, i) => { const a = Math.PI / 3 * i + Math.PI / 6; return [c.x + Math.cos(a) * radius, c.y + Math.sin(a) * radius * .5]; };
  const shape = (points, fill) => {
    pen.beginPath(); points.forEach(([x, y], i) => i ? pen.lineTo(x, y) : pen.moveTo(x, y)); pen.closePath();
    pen.fillStyle = pen.strokeStyle = fill; pen.lineWidth = .6; pen.fill(); pen.stroke();
  };

  const draw = () => {
    pen.clearRect(0, 0, width, height);
    for (const c of columns) {
      const p = [0, 1, 2, 3, 4, 5].map(i => corner(c, i)), floor = height + 2;
      const side = t => mix(far, near, .25 + c.depth * .75 - t + c.tone * .08);
      shape([p[0], p[1], [p[1][0], floor], [p[0][0], floor]], side(0));
      shape([p[1], p[2], [p[2][0], floor], [p[1][0], floor]], side(.16));
      const stone = light.map((v, i) => v + (dark[i] - v) * (c.depth * .6 + c.tone * .4)), moss = lichen.map((v, i) => v + (shade[i] - v) * c.tone);
      shape(p, mix(stone, moss, c.grown));
    }
  };

  const tick = () => {
    let moving = false;
    if (spread < .3) { spread += .0042; moving = true; }
    for (const c of columns) {
      const near = pointer ? Math.hypot(c.x - pointer.x, (c.y - pointer.y) * 1.4) < radius * 3.2 : false;
      const goal = near || c.across + c.tone * .1 < spread ? 1 : 0, gap = goal - c.grown;
      if (Math.abs(gap) > .01) { c.grown += gap * (goal ? .14 : .02); moving = true; } else c.grown = goal;
    }
    draw();
    running = moving;
    if (moving) requestAnimationFrame(tick);
  };
  const wake = () => { if (!running) { running = true; requestAnimationFrame(tick); } };

  hero.addEventListener('pointermove', e => {
    if (still.matches) return;
    const box = hero.getBoundingClientRect();
    pointer = { x: e.clientX - box.left, y: e.clientY - box.top }; wake();
  });
  hero.addEventListener('pointerleave', () => { pointer = null; wake(); });
  const resize = new ResizeObserver(() => { build(); if (still.matches) for (const c of columns) c.grown = c.across + c.tone * .1 < spread ? 1 : 0; draw(); wake(); });
  resize.observe(hero);
}
