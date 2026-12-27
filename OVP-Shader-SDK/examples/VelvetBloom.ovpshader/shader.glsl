vec4 effect(vec2 uv) {
  float isVert = float(passIndex);
  float vertAmt = clamp(isVert, 0.0, 1.0);
  vec2 px = vec2(1.0 / resolution.x, 1.0 / resolution.y);
  vec2 dir = mix(vec2(1.0, 0.0), vec2(0.0, 1.0), vertAmt);
  float spread = 1.0 + hazeAmt * 3.0;
  vec4 c0 = source(uv);
  vec4 c1 = source(vec2(clamp(uv.x + dir.x * px.x * spread, 0.0, 1.0), clamp(uv.y + dir.y * px.y * spread, 0.0, 1.0)));
  vec4 c2 = source(vec2(clamp(uv.x - dir.x * px.x * spread, 0.0, 1.0), clamp(uv.y - dir.y * px.y * spread, 0.0, 1.0)));
  vec4 c3 = source(vec2(clamp(uv.x + dir.x * px.x * 2.0 * spread, 0.0, 1.0), clamp(uv.y + dir.y * px.y * 2.0 * spread, 0.0, 1.0)));
  vec4 c4 = source(vec2(clamp(uv.x - dir.x * px.x * 2.0 * spread, 0.0, 1.0), clamp(uv.y - dir.y * px.y * 2.0 * spread, 0.0, 1.0)));
  vec3 blur = (c0.rgb * 0.4 + (c1.rgb + c2.rgb) * 0.25 + (c3.rgb + c4.rgb) * 0.05) / 1.0;
  float soft = smoothstep(0.2, 0.9, (blur.r + blur.g + blur.b) * 0.3333);
  vec3 col = mix(original(uv).rgb, blur + tint.rgb * 0.12 * soft, strength);
  float wave = sin(time * 1.2 + uv.x * 6.0) * 0.5 + 0.5;
  float waveB = cos(time * 1.1 + uv.y * 6.0) * 0.5 + 0.5;
  float grain = fract(wave * waveB * 5.0 + uv.x * 3.0);
  col = col + tint.rgb * grain * 0.03 * strength;
  return vec4(mix(blur, col, vertAmt), c0.a);
}
