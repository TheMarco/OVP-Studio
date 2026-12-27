vec4 effect(vec2 uv) {
  vec4 base = source(uv);
  float lum = base.r * 0.299 + base.g * 0.587 + base.b * 0.114;
  float cells = 20.0 + cellSize * 60.0;
  vec2 grid = vec2(fract(uv.x * cells), fract(uv.y * cells));
  vec2 cellCenter = vec2(grid.x - 0.5, (grid.y - 0.5) * (resolution.y / resolution.x));
  float dist = clamp(length(cellCenter), 0.0, 1.0);
  float dotR = clamp(lum * 0.5, 0.02, 0.5);
  float dotMask = 1.0 - smoothstep(dotR * 0.6, dotR, dist);
  float wave = sin(time * 1.0 + uv.x * 4.0) * 0.5 + 0.5;
  float waveB = cos(time * 0.9 + uv.y * 4.0) * 0.5 + 0.5;
  vec3 paper = mix(vec3(1.0, 1.0, 1.0), tint.rgb, 0.15);
  vec3 ink = mix(vec3(0.02, 0.02, 0.02), tint.rgb, 0.25 + wave * 0.1);
  vec3 col = mix(paper, ink, dotMask * (0.35 + strength * 0.65));
  col = mix(base.rgb, col, strength);
  float grain = fract(dotMask * 7.0 + waveB);
  col = col + tint.rgb * grain * 0.04 * strength;
  return vec4(col, base.a);
}
