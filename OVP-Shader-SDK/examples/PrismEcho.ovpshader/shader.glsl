vec4 effect(vec2 uv) {
  vec2 off = vec2(0.004 + echoAmt * 0.008, 0.0);
  vec4 redC = source(vec2(clamp(uv.x + off.x, 0.0, 1.0), uv.y));
  vec4 greenC = source(uv);
  vec4 blueC = source(vec2(clamp(uv.x - off.x, 0.0, 1.0), uv.y));
  vec3 prism = vec3(redC.r, greenC.g, blueC.b);
  vec4 past = previous(uv);
  float fb = 0.25 + echoAmt * 0.25;
  vec3 trail = mix(prism, past.rgb, fb * strength);
  float shimmer = sin(time * 3.0 + uv.y * 30.0) * 0.5 + 0.5;
  float shimmerB = cos(time * 2.0 + uv.x * 20.0) * 0.5 + 0.5;
  float soft = smoothstep(0.3, 0.9, shimmer * 0.6 + shimmerB * 0.4);
  float grain = fract(trail.r * 3.0 + uv.x * 5.0 + shimmer * 0.5);
  vec3 col = mix(prism, trail, 0.6) + tint.rgb * (soft * 0.08 + grain * 0.03) * strength;
  return vec4(col, greenC.a);
}
