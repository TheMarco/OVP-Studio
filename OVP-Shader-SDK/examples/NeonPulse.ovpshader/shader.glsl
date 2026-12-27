vec4 effect(vec2 uv) {
  vec4 base = source(uv);
  float musicMix = audio.bass * 0.5 + audio.mid * 0.3 + audio.high * 0.2;
  float energy = 0.25 + 0.75 * clamp(musicMix + audio.beat * 0.4, 0.0, 1.0);
  float waveA = sin(uv.x * 18.0 + uv.y * 12.0 + time * (1.0 + speedVal * 4.0)) * 0.5 + 0.5;
  float waveB = cos(uv.x * 10.0 - uv.y * 14.0 + time * 1.7) * 0.5 + 0.5;
  float soft = smoothstep(0.2, 0.8, waveA * 0.6 + waveB * 0.4);
  float grid = fract(uv.x * 12.0) * fract(uv.y * 12.0);
  vec3 mint = tint.rgb;
  vec3 col = mix(base.rgb, mint, soft * 0.25 * energy * strength + grid * 0.1 * energy * strength);
  col = col + mint * soft * energy * strength * 0.6;
  return vec4(col, max(base.a, clamp(max(col.r, max(col.g, col.b)) * 2.5, 0.0, 1.0)));
}
