vec4 effect(vec2 uv) {
  vec2 center = vec2(0.5, 0.45);
  float aspect = clamp(resolution.x / resolution.y, 0.5, 2.5);
  vec2 q = vec2((uv.x - center.x) * aspect, uv.y - center.y);
  float radius = clamp(length(q), 0.0, 1.0);
  float pulse = sin(time * 1.4) * 0.5 + 0.5;
  float core = 1.0 - smoothstep(0.0, 0.28 + flareAmt * 0.12, radius);
  float halo = 1.0 - smoothstep(0.05, 0.75, radius);
  float raysA = sin((q.x + q.y) * 46.0 + time * 1.8) * 0.5 + 0.5;
  float raysB = cos((q.x - q.y) * 38.0 - time * 1.2) * 0.5 + 0.5;
  float rays = raysA * raysB * halo * (0.35 + flareAmt * 0.65);
  float bands = fract(radius * 9.0 - time * 0.25);
  float softBand = smoothstep(0.3, 0.7, bands) * halo * 0.2;
  vec3 warm = tint.rgb;
  vec3 col = warm * (core * (1.2 + pulse * 0.6) + halo * 0.55 * strength + rays * 0.7 * strength + softBand * strength);
  col = mix(vec3(0.02, 0.02, 0.04), col, clamp(strength + 0.35, 0.0, 1.0));
  return vec4(col, 1.0);
}
