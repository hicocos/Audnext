// Fixed RGB displacement maps for the compositor. Regenerate with node make-lenses.mjs.
// The first two channels store the signed view-plane offset for a ray entering
// a rounded glass edge. A neutral centre leaves the material optically flat.
import { writeFileSync } from "node:fs";
import { crc32, deflateSync } from "node:zlib";

function uint(n) {
  const b = Buffer.alloc(4);
  b.writeUInt32BE(n);
  return b;
}

function chunk(name, body) {
  const data = Buffer.concat([Buffer.from(name), body]);
  return Buffer.concat([uint(body.length), data, uint(crc32(data))]);
}

function lens(name, width, height, radius, bevel) {
  const pixels = Buffer.alloc(height * (width * 3 + 1));
  const encode = (n) => Math.round(127.5 + 127.5 * Math.max(-1, Math.min(1, n)));
  const edge = (v, max) => v - Math.min(max - radius, Math.max(radius, v));
  let i = 0;
  for (let y = 0; y < height; y++) {
    i++; // PNG scanline filter: none
    for (let x = 0; x < width; x++) {
      const dx = edge(x + 0.5, width);
      const dy = edge(y + 0.5, height);
      const r = Math.hypot(dx, dy);
      const depth = Math.max(0, Math.min(1, (radius - r) / bevel));
      // A cubic edge with a smooth tangent to the central pane. Snell's law
      // gives the refracted direction inside glass (index of refraction 1.5).
      const incident = Math.atan(2.6 * (1 - depth) ** 2);
      const ray = incident - Math.asin(Math.sin(incident) / 1.5);
      const offset = (Math.tan(ray) * 1.5) / (r || 1);
      pixels[i++] = encode(-dx * offset);
      pixels[i++] = encode(-dy * offset);
      pixels[i++] = 0;
    }
  }
  writeFileSync(
    new URL("./src/assets/" + name + ".png", import.meta.url),
    Buffer.concat([
      Buffer.from("89504e470d0a1a0a", "hex"),
      chunk("IHDR", Buffer.concat([uint(width), uint(height), Buffer.from([8, 2, 0, 0, 0])])),
      chunk("IDAT", deflateSync(pixels, { level: 9 })),
      chunk("IEND", Buffer.alloc(0)),
    ]),
  );
}

lens("dock-lens", 768, 136, 68, 28);
lens("control-lens", 224, 120, 55, 27);
lens("round-lens", 144, 144, 72, 32);
