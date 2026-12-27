fn effect(uv: vec2<f32>) -> vec4<f32> {
  let base = source(uv);
  let lum = base.r * 0.299 + base.g * 0.587 + base.b * 0.114;
  let shade = 1.0 - smoothstep(0.15, 0.85, lum);
  let light = smoothstep(0.35, 0.95, lum);
  let wave = sin(uv.x * 8.0 + time * 0.8) * 0.5 + 0.5;
  let waveB = cos(uv.y * 8.0 - time * 0.7) * 0.5 + 0.5;
  let grain = fract(lum * 5.0 + uv.x * 3.0 + wave * 0.5);
  var col = mix(base.rgb, mix(shadeTint.rgb, lightTint.rgb, clamp(lum, 0.0, 1.0)), 0.35 * strength);
  col = mix(base.rgb, col + shadeTint.rgb * shade * 0.25 * strength + lightTint.rgb * light * 0.25 * strength, strength);
  col = col + (shadeTint.rgb + lightTint.rgb) * 0.5 * grain * 0.05 * strength + vec3<f32>(wave * 0.02, waveB * 0.02, 0.0) * strength;
  return vec4<f32>(col, base.a);
}
