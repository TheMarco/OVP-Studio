vec4 effect(vec2 uv) {
  float flow = time * (0.4 + flowAmt * 1.6);
  float waveA = sin(uv.y * 14.0 + flow + sin(uv.x * 10.0 + flow * 0.7) * 1.5);
  float waveB = cos(uv.x * 12.0 - flow * 0.8 + sin(uv.y * 8.0 + flow) * 1.2);
  vec2 warp = vec2(waveA, waveB) * 0.02 * (0.2 + strength);
  vec2 cuv = vec2(clamp(uv.x + warp.x, 0.0, 1.0), clamp(uv.y + warp.y, 0.0, 1.0));
  vec4 base = source(cuv);
  float sheen = smoothstep(0.1, 0.9, waveA * 0.5 + 0.5) * smoothstep(0.1, 0.9, waveB * 0.5 + 0.5);
  float sparkle = fract(sheen * 4.0 + uv.x * 3.0 + uv.y * 2.0);
  vec3 chrome = mix(base.rgb, tint.rgb, 0.35 * strength);
  vec3 col = mix(base.rgb, chrome + sheen * 0.35 * strength, strength);
  col = col + tint.rgb * sparkle * 0.08 * strength;
  return vec4(col, base.a);
}
