#version 300 es
precision highp float;
precision highp int;
in vec2 v_uv;
uniform sampler2D u_scene;
uniform highp sampler2D u_bodyDepth;
uniform sampler2D u_bodyCloud;
uniform highp sampler2D u_bodyPortals;
uniform highp sampler2D u_bodyCloudDepth;
uniform mat4 u_bodyInvProjection;
uniform mat4 u_bodyPrevious;
uniform vec2 u_bodySize;
uniform float u_bodyTime;
uniform float u_bodyBlur;
uniform bool u_bodySrgb;
uniform int u_bodyPreset;
uniform bool u_bodyReduce;
out vec4 o_color;

vec3 viewPoint(vec2 uv, float depth) {
    vec4 p = u_bodyInvProjection * vec4(uv * 2.0 - 1.0, depth, 1.0);
    return p.xyz / max(p.w, 0.000001);
}

const vec3 lamp = vec3(0.32, -0.46, -0.25);
const vec3 lampAxis = vec3(-0.055, -0.035, -0.997876);
const vec3 lumaWeights = vec3(0.2126, 0.7152, 0.0722);

float flashlight(vec3 ray, vec2 cones) {
    float radius2 = dot(ray, ray);
    float radius = sqrt(radius2);
    float cone = smoothstep(cones.x, cones.y, dot(ray, lampAxis) / max(radius, 0.001));
    return cone * (1.0 - smoothstep(32.0, 95.0, radius)) / (1.0 + 0.0025 * radius2);
}

vec2 sceneUv(vec2 uv) {
    vec2 inset = 0.5 / u_bodySize;
    return clamp(uv, inset, 1.0 - inset);
}

vec3 surface(vec2 uv, float depth) {
    vec3 rgb = max(texture(u_scene, uv).rgb, 0.0);
    if (!u_bodySrgb) rgb = pow(clamp(rgb, 0.0, 1.0), vec3(1.0 / 2.2));
    if (u_bodyPreset == 1) return rgb * 0.26;
    if (u_bodyPreset == 3) return rgb;
    vec2 cones = u_bodyPreset == 2 ? vec2(0.94, 0.991) : vec2(0.75, 0.968);
    float light = flashlight(viewPoint(uv, depth) - lamp, cones);
    return rgb * (0.013 + light * 0.85);
}

// 5×7 camcorder glyphs. The soft edge and a faint horizontal ghost emulate tape bleed.
const uvec2 glyphs[9] = uvec2[9](
    uvec2(0x637ef6eu, 14u), uvec2(0x37b76f6eu, 14u), uvec2(0xc6319c6u, 15u), // 9, 8, 1
    uvec2(0x37bf630eu, 14u), uvec2(0x18430860u, 8u), uvec2(0x6370c7eu, 30u), // 6, /, 3
    uvec2(0x35cf6f7eu, 27u), uvec2(0x318f631fu, 31u), uvec2(0x318c630fu, 15u)  // R, E, C
);
const int dateStamp[9] = int[9](2, 0, 1, 3, 4, 5, 4, 2, 0);

float glyphPixel(int glyph, ivec2 p) {
    if (p.x < 0 || p.x >= 5 || p.y < 0 || p.y >= 7) return 0.0;
    uvec2 data = glyphs[glyph];
    uint row = p.y == 6 ? data.y : data.x >> uint(p.y * 5);
    return float((row >> uint(4 - p.x)) & 1u);
}

float glyphMask(int glyph, vec2 p) {
    p -= 0.5;
    ivec2 cell = ivec2(floor(p));
    vec2 f = smoothstep(vec2(0.18), vec2(0.82), fract(p));
    return mix(mix(glyphPixel(glyph, cell), glyphPixel(glyph, cell + ivec2(1, 0)), f.x),
        mix(glyphPixel(glyph, cell + ivec2(0, 1)), glyphPixel(glyph, cell + 1), f.x), f.y);
}

vec3 tapeStamp(vec2 frame, float aperture, float grain) {
    // Layout in aperture pixels, independent of the lens and the output resolution.
    vec2 p = (frame + 0.5) * vec2(aperture * u_bodySize.x / u_bodySize.y, 1.0) * 300.0;
    vec2 date = p - vec2(14.0, 273.0);
    vec2 rec = p - vec2(27.0, 15.0);
    float ink = 0.0;
    if (date.x >= 0.0 && date.x < 54.0 && date.y >= -1.0 && date.y < 8.0) {
        int index = int(date.x / 6.0);
        vec2 cell = vec2(mod(date.x, 6.0), date.y);
        ink = 0.85 * glyphMask(dateStamp[index], cell) + 0.15 * glyphMask(dateStamp[index], cell - vec2(0.67, 0.0));
    }
    if (rec.x >= 0.0 && rec.x < 18.0 && rec.y >= -1.0 && rec.y < 8.0) {
        int index = int(rec.x / 6.0);
        vec2 cell = vec2(mod(rec.x, 6.0), rec.y);
        ink = 0.85 * glyphMask(6 + index, cell) + 0.15 * glyphMask(6 + index, cell - vec2(0.67, 0.0));
    }
    float dotMask = 1.0 - smoothstep(2.1, 3.4, length(p - vec2(20.0, 18.5)));
    return (vec3(0.76, 0.73, 0.59) * ink + vec3(0.80, 0.18, 0.085) * dotMask) * (1.0 + 0.10 * grain);
}

vec3 withPortal(vec3 scene, vec4 portal) {
    vec3 emission = max(portal.rgb, vec3(0.0)) / max(portal.a, 0.0001);
    return mix(scene, sqrt(emission) * 0.88, portal.a);
}

vec3 infrared(vec3 color) {
    return vec3(0.16, 1.0, 0.28) * clamp(dot(color, lumaWeights), 0.0, 1.0);
}

void main() {
    o_color = vec4(0.0, 0.0, 0.0, 1.0);
    bool tape = u_bodyPreset == 1;
    bool tunnel = u_bodyPreset == 2;
    bool night = u_bodyPreset == 3;
    float aperture = min(1.0, (tunnel ? 1.10 : 1.45) * u_bodySize.y / u_bodySize.x);
    vec2 frame = (v_uv - 0.5) / vec2(aperture, 1.0);
    if (abs(frame.x) >= 0.5) return;
    float radius = length(frame);
    vec2 lens = frame * (0.80 * (1.0 + 0.68 * dot(frame, frame)));
    vec2 uv = 0.5 + lens * vec2(aperture, 1.0);
    if (tape && !u_bodyReduce) {
        // Smooth tracking drift varies by scanline, with no luminance pulses.
        uv.x += aperture * (0.005 * sin(1.6 * u_bodyTime)
            + 0.003 * sin(24.0 * frame.y - 2.2 * u_bodyTime));
    }
    uv = sceneUv(uv);
    float depth = texture(u_bodyDepth, uv).r;
    vec3 scatter = vec3(0.0);
    if (!tape && !night) {
        // An angular glow has no scene-depth cutoff or occlusion silhouette.
        vec3 direction = normalize(viewPoint(uv, 1.0));
        float angle = dot(direction, lampAxis);
        float cone = tunnel ? smoothstep(0.96, 0.995, angle) : smoothstep(0.88, 0.985, angle);
        scatter = vec3(0.79, 0.89, 1.0) * 0.021 * cone;
    }
    float grainFrame = u_bodyReduce ? 0.0 : floor(u_bodyTime * 24.0);
    float grain = fract(sin(dot(gl_FragCoord.xy + grainFrame, vec2(12.9898, 78.233))) * 43758.54) - 0.5;
    vec3 stamp = tapeStamp(frame, aperture, grain);
    vec4 portal = texture(u_bodyPortals, uv);
    vec4 cloud = texture(u_bodyCloud, uv);
    float cloudDepth = texture(u_bodyCloudDepth, uv).r;
    bool visibleCloud = cloud.a > 0.0 && cloudDepth > depth;
    // Cloud coverage is separate from the bright composited sky. Preserve its shape in near-black.
    if (visibleCloud) {
        float shade = 0.003 + 0.024 * sqrt(clamp(dot(cloud.rgb, lumaWeights), 0.0, 1.0));
        scatter += vec3(0.86, 0.93, 1.0) * shade * cloud.a * (1.0 - smoothstep(0.45, 0.69, radius));
    }

    vec3 color = vec3(0.0);
    if (depth > 0.0 && !visibleCloud) {
        vec4 previous = u_bodyPrevious * vec4(viewPoint(uv, depth), 1.0);
        vec2 velocity = vec2(0.0);
        if (previous.w > 0.0) {
            velocity = (previous.xy / previous.w * 0.5 + 0.5 - uv) * u_bodyBlur;
            velocity *= min(1.0, 0.065 / max(length(velocity), 0.00001));
        }
        color = surface(uv, depth);
        float weight = 1.0;
        if (length(velocity * u_bodySize) > 0.8) {
            // Reject samples across depth discontinuities so motion does not smear the sky onto the ground.
            for (int i = 1; i <= 8; ++i) {
                vec2 sampleUv = sceneUv(uv + velocity * (float(i) / 8.0 - 0.5));
                float z = texture(u_bodyDepth, sampleUv).r;
                if (z > 0.0 && abs(z - depth) < 0.42 * depth) {
                    color += surface(sampleUv, z);
                    weight += 1.0;
                }
            }
        }
        color /= weight;
        if (!night && max(color.r, max(color.g, color.b)) > 0.001) {
            vec2 split = vec2(aperture, 1.0) * (tape ? 0.008 : 0.0025) * radius;
            vec2 redUv = sceneUv(uv + split);
            vec2 blueUv = sceneUv(uv - split);
            float zr = texture(u_bodyDepth, redUv).r;
            float zb = texture(u_bodyDepth, blueUv).r;
            if (zr > 0.0) color.r = mix(color.r, surface(redUv, zr).r, 0.5);
            if (zb > 0.0) color.b = mix(color.b, surface(blueUv, zb).b, 0.5);
        }
        float luminance = dot(color, lumaWeights);
        if (night) {
            color = vec3(0.80 * pow(clamp(luminance, 0.0, 1.0), 0.64));
        } else if (tape) {
            float scanline = 1.0 - 0.13 * (0.5 + 0.5 * cos(gl_FragCoord.y * 2.094395));
            color = mix(vec3(luminance), color, 0.42) * vec3(1.15, 1.02, 0.86) * scanline;
        } else {
            color = pow(clamp(mix(vec3(luminance), color, 0.80), 0.0, 1.0), vec3(0.98));
            color *= vec3(0.975, 1.025, 1.05) * 0.49;
        }
        color *= 1.0 + (tape ? 0.36 : 0.15) * grain;
        color *= tunnel ? (1.0 - smoothstep(0.19, 0.47, radius))
            : (1.0 - smoothstep(0.45, 0.65, radius)) * (1.0 - 0.34 * smoothstep(0.39, 0.50, abs(frame.x)));
    }
    color = withPortal(color + scatter, portal) + stamp;
    o_color.rgb = night ? infrared(color) : color;
}
