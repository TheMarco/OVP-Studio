vec4 effect(vec2 uv) {
  float flow = time * (0.3 + veilAmt * 1.2);
  float bandA = sin(uv.x * 9.0 + flow + sin(uv.x * 5.0 + uv.y * 7.0 + flow * 0.8) * 1.4);
  float bandB = cos(uv.x * 6.0 - flow * 0.7 + uv.y * 10.0);
  float curtain = (bandA * 0.5 + 0.5) * 0.6 + (bandB * 0.5 + 0.5) * 0.4;
  float vertical = 1.0 - smoothstep(0.1, 0.85, uv.y);
  float fadeTop = smoothstep(0.0, 0.35, uv.y);
  float glow = smoothstep(0.35, 0.85, curtain) * vertical;
  float shimmer = fract(curtain * 3.0 + flow * 0.4 + uv.x * 2.0);
  vec3 col = tint.rgb * (0.7 + shimmer * 0.5) + vec3(0.2, 0.35, 0.5) * (1.0 - curtain) * 0.3;
  float alpha = clamp(glow * strength * 0.85 + shimmer * 0.05 * strength, 0.0, 1.0) * fadeTop;
  vec3 outCol = mix(vec3(0.0, 0.0, 0.0), col, clamp(alpha + 0.2, 0.0, 1.0));
  return vec4(outCol, alpha);
}
