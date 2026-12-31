@group(0) @binding(0) var atlas: texture_2d<f32>;

struct Vertex {
  @builtin(position) position: vec4f,
  @location(0) uv: vec2f,
  @location(1) color: vec3f,
}

@vertex
fn vertex(@builtin(vertex_index) index: u32, @location(0) rect: vec4f,
          @location(1) mask: vec4f, @location(2) color: vec3f, @location(3) skew: f32) -> Vertex {
  let corner = array<vec2f, 6>(
    vec2f(0, 0), vec2f(0, 1), vec2f(1, 0),
    vec2f(1, 0), vec2f(0, 1), vec2f(1, 1)
  )[index];
  let xy = rect.xy + corner * rect.zw + vec2f((0.5 - corner.y) * skew, 0);
  return Vertex(vec4f(xy, 0, 1), mask.xy + corner * mask.zw, color);
}

@fragment
fn fragment(in: Vertex) -> @location(0) vec4f {
  var alpha = 1.0;
  if in.uv.x >= 0.0 {
    alpha = textureLoad(atlas, vec2i(in.uv), 0).r;
  }
  return vec4f(in.color, alpha);
}
