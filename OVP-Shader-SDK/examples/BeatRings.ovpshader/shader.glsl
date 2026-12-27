vec4 effect(vec2 uv) {
  vec4 base = source(uv);
  vec2 center = vec2(0.5, 0.5);
  float aspect = clamp(resolution.x / resolution.y, 0.5, 2.5);
  vec2 q = vec2((uv.x - center.x) * aspect, uv.y - center.y);
  float radius = clamp(length(q), 0.0, 1.0);
  float energy = 0.2 + 0.8 * clamp(audio.bass * 0.55 + audio.mid * 0.25 + audio.high * 0.2 + audio.beat * 0.45, 0.0, 1.0);
  float ringPos = fract(radius * (4.0 + ringAmt * 6.0) - time * (0.4 + energy * 0.8));
  float ring = 1.0 - smoothstep(0.0, 0.28, abs(ringPos - 0.5));
  float falloff = 1.0 - smoothstep(0.05, 0.65, radius);
  float pulse = sin(time * 2.2 + radius * 20.0) * 0.5 + 0.5;
  float pulseB = cos(time * 1.8 + radius * 16.0) * 0.5 + 0.5;
  float soft = smoothstep(0.2, 0.8, pulse);
  vec3 glowCol = tint.rgb * ring * falloff * energy;
  vec3 col = mix(base.rgb, base.rgb + glowCol * (0.6 + strength), strength * 0.85);
  col = col + tint.rgb * pulse * pulseB * falloff * 0.12 * energy * strength;
  col = mix(col, tint.rgb, soft * ring * 0.15 * strength);
  return vec4(col, max(base.a, clamp(max(col.r, max(col.g, col.b)) * 2.5, 0.0, 1.0)));
}
