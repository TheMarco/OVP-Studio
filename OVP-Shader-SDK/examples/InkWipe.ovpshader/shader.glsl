vec4 effect(vec2 uv) {
  vec4 fromC = source(uv);
  vec4 toC = aux(uv);
  float edge = uv.x * 0.7 + uv.y * 0.3 + (sin(uv.x * 12.0 + time * 0.6) * 0.5 + 0.5) * 0.18 + (cos(uv.y * 10.0 - time * 0.5) * 0.5 + 0.5) * 0.12;
  float soft = 0.08 + softEdge * 0.35;
  float mask = 1.0 - smoothstep(progress * (1.3 + 2.0 * soft) - 2.0 * soft, progress * (1.3 + 2.0 * soft), edge);
  float inkLine = smoothstep(progress - soft - 0.06, progress, edge) - smoothstep(progress, progress + soft + 0.06, edge);
  float inkAmt = clamp(inkLine, 0.0, 1.0);
  vec3 col = mix(fromC.rgb, toC.rgb, clamp(mask, 0.0, 1.0));
  col = mix(col, edgeTint.rgb, inkAmt * 0.85);
  float grain = fract(edge * 24.0 + uv.x * 4.0);
  col = col + edgeTint.rgb * grain * 0.05 * inkAmt;
  float alpha = mix(fromC.a, toC.a, clamp(mask, 0.0, 1.0));
  float atStart = 1.0 - smoothstep(0.0, 0.001, progress);
  float atEnd = smoothstep(0.999, 1.0, progress);
  vec3 pick = mix(col, fromC.rgb, clamp(atStart, 0.0, 1.0));
  pick = mix(pick, toC.rgb, clamp(atEnd, 0.0, 1.0));
  float pickA = mix(alpha, fromC.a, clamp(atStart, 0.0, 1.0));
  pickA = mix(pickA, toC.a, clamp(atEnd, 0.0, 1.0));
  return vec4(pick, pickA);
}
