// colours premultiplied, lengths in target pixels

cbuffer Draw : register(b0)
{
    float4 uView;      // xy: target size, zw: 1 / size
    float4 uRect;      // the quad: x0 y0 x1 y1
    float4 uSource;    // image: source uv u0 v0 u1 v1. shape, glass: the shape x0 y0 x1 y1
    float4 uColor;     // shape fill. image: rgb multiplier, a opacity. glass: a wash laid over it, a amount
    float4 uColor2;    // shape border. loupe grid colour
    float4 uShape;     // x radius  y border width  z opacity  w flags (1 opaque image, 2 point sampling, 4 pixel grid)
    float4 uShadow;    // shapes: x opacity  y offset down  z softness  w spread
                       // glass and lens: x opacity at the outline  y offset down (dips)  z reach (dips)
    float4 uHole;      // image: the lit area x0 y0 x1 y1 (x1 <= x0: none)
    float4 uHole2;     // x lit area radius  y brightness outside  z brightness inside
    float4 uClip;      // x0 y0 x1 y1 (x1 <= x0: none)
    float4 uGlassA;    // glass: x thickness (share of the rim)  y rim (share of the short side)  z rim at most (dips)
                       // w zoom. lens: x thickness  y rim at most (dips)  z rim (share of the short side)  w zoom
    float4 uGlassB;    // glass: x dispersion  y frost sigma (dips)  z saturation  w luminance
                       // lens: x frost sigma (dips)  y z w the glass saturation, luminance and contrast
    float4 uGlassC;    // glass: x contrast  y rim light  z rim line width (dips)  w inner dark line
                       // lens: x brightness  y highlight  z dark line  w light angle (degrees)
    float4 uGlassD;    // glass: x light angle (degrees)  y frost left at the very edge
                       // both: z backdrop brightness  w last pyramid level
    float4 uTint;      // rgb, a amount
    float4 uBackdrop;  // xy: target px + this = backdrop px. zw: backdrop size
    float4 uExtra;     // loupe: x grid cell size, y grid strength. down pass: zw source texel size
                       // glass, lens: x px per dip  y 1 when the system cuts the corners
};

Texture2D tImage : register(t0);
SamplerState sLinear : register(s0);
SamplerState sPoint : register(s1);
SamplerState sAnisotropic : register(s2);

static const float REFRACTIVE_INDEX = 1.5;
static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

struct VSOut
{
    float4 position : SV_Position;
    float2 pixel : TEXCOORD0;
};

VSOut VSQuad(uint id : SV_VertexID)
{
    float2 corner = float2(id & 1, id >> 1);
    float2 pixel = lerp(uRect.xy, uRect.zw, corner);
    VSOut output;
    output.pixel = pixel;
    output.position = float4(pixel * uView.zw * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return output;
}

float BoxDistance(float2 offset, float2 halfSize, float radius)
{
    float2 corner = abs(offset) - halfSize + radius;
    return length(max(corner, 0.0)) + min(max(corner.x, corner.y), 0.0) - radius;
}

float BoxDistanceNormal(float2 offset, float2 halfSize, float radius, out float2 normal)
{
    float2 corner = abs(offset) - (halfSize - radius);
    float2 side = float2(offset.x >= 0.0 ? 1.0 : -1.0, offset.y >= 0.0 ? 1.0 : -1.0);
    if (corner.x > 0.0 && corner.y > 0.0)
    {
        float cornerDistance = length(corner);
        normal = corner / cornerDistance * side;
        return cornerDistance - radius;
    }
    normal = corner.x > corner.y ? float2(side.x, 0.0) : float2(0.0, side.y);
    return max(corner.x, corner.y) - radius;
}

float ClipCoverage(float2 pixel)
{
    if (uClip.z <= uClip.x)
        return 1.0;
    float2 fromStart = pixel - uClip.xy;
    float2 toEnd = uClip.zw - pixel;
    return saturate(min(min(fromStart.x, toEnd.x), min(fromStart.y, toEnd.y)) + 0.5);
}

float Logistic(float signedDistance, float softness)
{
    return 1.0 / (1.0 + exp(clamp(1.702 * signedDistance / max(softness * 0.5, 0.01), -30.0, 30.0)));
}

float4 PSShape(VSOut input) : SV_Target
{
    float2 center = (uSource.xy + uSource.zw) * 0.5;
    float2 halfSize = (uSource.zw - uSource.xy) * 0.5;
    float radius = min(uShape.x, min(halfSize.x, halfSize.y));
    float edgeDistance = BoxDistance(input.pixel - center, halfSize, radius);
    float fill = saturate(0.5 - edgeDistance);

    float4 shadow = 0;
    if (uShadow.x > 0.0)
    {
        float spread = uShadow.w;
        float2 shadowOffset = input.pixel - center - float2(0.0, uShadow.y);
        float shadowDistance = BoxDistance(shadowOffset, halfSize + spread, radius + spread);
        shadow = float4(0, 0, 0, uShadow.x * Logistic(shadowDistance, uShadow.z));
    }

    float inner = uShape.y > 0.0 ? saturate(0.5 - (edgeDistance + uShape.y)) : fill;
    float4 body = uColor * inner + uColor2 * (fill - inner);
    float4 result = body + shadow * (1.0 - body.a);
    return result * uShape.z * ClipCoverage(input.pixel);
}

float4 PSImage(VSOut input) : SV_Target
{
    float2 along = (input.pixel - uRect.xy) / (uRect.zw - uRect.xy);
    float2 uv = lerp(uSource.xy, uSource.zw, along);
    uint flags = (uint)uShape.w;
    float4 smooth = tImage.Sample(sLinear, uv);
    float4 sharp = tImage.SampleLevel(sPoint, uv, 0);
    float4 color = (flags & 2) ? sharp : smooth;
    if (flags & 1)
        color.a = 1.0;

    float lit = uHole2.y;
    if (uHole.z > uHole.x)
    {
        float2 holeCenter = (uHole.xy + uHole.zw) * 0.5;
        float2 holeHalfSize = (uHole.zw - uHole.xy) * 0.5;
        float holeRadius = min(uHole2.x, min(holeHalfSize.x, holeHalfSize.y));
        float holeDistance = BoxDistance(input.pixel - holeCenter, holeHalfSize, holeRadius);
        lit = lerp(uHole2.y, uHole2.z, saturate(0.5 - holeDistance));
    }
    color.rgb *= lit * uColor.rgb;

    if (flags & 4)
    {
        float2 cell = (input.pixel - uRect.xy) / uExtra.x;
        float2 fromLine = abs(frac(cell + 0.5) - 0.5) * uExtra.x;
        float edge = saturate(1.0 - min(fromLine.x, fromLine.y));
        color.rgb = lerp(color.rgb, uColor2.rgb * color.a, edge * uExtra.y);
    }

    float coverage = 1.0;
    if (uShape.x > 0.0)
    {
        float2 rectCenter = (uRect.xy + uRect.zw) * 0.5;
        float2 rectHalfSize = (uRect.zw - uRect.xy) * 0.5;
        float rectRadius = min(uShape.x, min(rectHalfSize.x, rectHalfSize.y));
        coverage = saturate(0.5 - BoxDistance(input.pixel - rectCenter, rectHalfSize, rectRadius));
    }
    return color * (uColor.a * uShape.z * coverage * ClipCoverage(input.pixel));
}

// jimenez 13 tap downsample
float4 PSDownsample(VSOut input) : SV_Target
{
    float2 uv = input.pixel * uView.zw;
    float2 texel = uExtra.zw;
    float4 center = tImage.SampleLevel(sLinear, uv, 0);
    float4 farTopLeft = tImage.SampleLevel(sLinear, uv + texel * float2(-2, -2), 0);
    float4 farTop = tImage.SampleLevel(sLinear, uv + texel * float2(0, -2), 0);
    float4 farTopRight = tImage.SampleLevel(sLinear, uv + texel * float2(2, -2), 0);
    float4 farLeft = tImage.SampleLevel(sLinear, uv + texel * float2(-2, 0), 0);
    float4 farRight = tImage.SampleLevel(sLinear, uv + texel * float2(2, 0), 0);
    float4 farBottomLeft = tImage.SampleLevel(sLinear, uv + texel * float2(-2, 2), 0);
    float4 farBottom = tImage.SampleLevel(sLinear, uv + texel * float2(0, 2), 0);
    float4 farBottomRight = tImage.SampleLevel(sLinear, uv + texel * float2(2, 2), 0);
    float4 nearTopLeft = tImage.SampleLevel(sLinear, uv + texel * float2(-1, -1), 0);
    float4 nearTopRight = tImage.SampleLevel(sLinear, uv + texel * float2(1, -1), 0);
    float4 nearBottomLeft = tImage.SampleLevel(sLinear, uv + texel * float2(-1, 1), 0);
    float4 nearBottomRight = tImage.SampleLevel(sLinear, uv + texel * float2(1, 1), 0);
    return center * 0.125 + (farTopLeft + farTopRight + farBottomLeft + farBottomRight) * 0.03125
        + (farTop + farLeft + farRight + farBottom) * 0.0625
        + (nearTopLeft + nearTopRight + nearBottomLeft + nearBottomRight) * 0.125;
}

// hyperglass, ported from rustyfiles glass.hlsl
// sigma px is pyramid level log2(1.2 * sigma)

static const float MAX_LOD = 8.0;

// 1 - (1 - depth)^4 without the cancellation
float HeightProfile(float depth)
{
    float quartic = depth * (4.0 - depth * (6.0 - depth * (4.0 - depth)));
    return pow(max(quartic, 0.0), 0.25);
}

float RimShift(float depth, float rimWidth, float thickness)
{
    if (depth >= 1.0)
        return 0.0;
    float here = max(depth, 0.001);
    float next = min(here + 0.001, 1.0);
    float slope = (HeightProfile(next) - HeightProfile(here)) / 0.001 * thickness / rimWidth;
    float incidence = atan(slope);
    float refraction = asin(sin(incidence) / REFRACTIVE_INDEX);
    return thickness * tan(incidence - refraction);
}

float SigmaToLod(float sigmaPixels)
{
    return min(min(log2(max(1.0, 1.2 * sigmaPixels)), MAX_LOD), uGlassD.w);
}

float3 TapCubic(float2 read)
{
    float2 cellCenter = floor(read - 0.5) + 0.5;
    float2 fraction = read - cellCenter;
    float2 weight0 = fraction * (-0.5 + fraction * (1.0 - 0.5 * fraction));
    float2 weight1 = 1.0 + fraction * fraction * (-2.5 + 1.5 * fraction);
    float2 weight2 = fraction * (0.5 + fraction * (2.0 - 1.5 * fraction));
    float2 weight3 = fraction * fraction * (-0.5 + 0.5 * fraction);
    float2 weight12 = weight1 + weight2;
    float2 uv0 = (cellCenter - 1.0) / uBackdrop.zw;
    float2 uv3 = (cellCenter + 2.0) / uBackdrop.zw;
    float2 uv12 = (cellCenter + weight2 / weight12) / uBackdrop.zw;
    float3 sum = tImage.SampleLevel(sLinear, float2(uv0.x, uv0.y), 0).rgb * (weight0.x * weight0.y);
    sum += tImage.SampleLevel(sLinear, float2(uv12.x, uv0.y), 0).rgb * (weight12.x * weight0.y);
    sum += tImage.SampleLevel(sLinear, float2(uv3.x, uv0.y), 0).rgb * (weight3.x * weight0.y);
    sum += tImage.SampleLevel(sLinear, float2(uv0.x, uv12.y), 0).rgb * (weight0.x * weight12.y);
    sum += tImage.SampleLevel(sLinear, float2(uv12.x, uv12.y), 0).rgb * (weight12.x * weight12.y);
    sum += tImage.SampleLevel(sLinear, float2(uv3.x, uv12.y), 0).rgb * (weight3.x * weight12.y);
    sum += tImage.SampleLevel(sLinear, float2(uv0.x, uv3.y), 0).rgb * (weight0.x * weight3.y);
    sum += tImage.SampleLevel(sLinear, float2(uv12.x, uv3.y), 0).rgb * (weight12.x * weight3.y);
    sum += tImage.SampleLevel(sLinear, float2(uv3.x, uv3.y), 0).rgb * (weight3.x * weight3.y);
    return saturate(sum);
}

float3 TapSmooth(float2 read, float2 gradientX, float2 gradientY, float major, float lodFrost)
{
    float2 uv = read / uBackdrop.zw;
    float frostShare = saturate(lodFrost * 2.0);
    float3 frosted = 0, sharp = 0;
    if (frostShare > 0.0)
        frosted = tImage.SampleLevel(sLinear, uv, max(lodFrost, log2(max(major, 1.0)) - 1.0)).rgb;
    if (frostShare < 1.0)
    {
        sharp = tImage.SampleGrad(sAnisotropic, uv, gradientX / uBackdrop.zw, gradientY / uBackdrop.zw).rgb;
        if (major < 1.5)
            sharp = lerp(TapCubic(read), sharp, smoothstep(1.05, 1.5, major));
    }
    return lerp(sharp, frosted, frostShare);
}

float3 Grade(float3 color, float saturation, float luminance, float contrast)
{
    float gray = dot(color, LUMA);
    color = saturate(lerp(float3(gray, gray, gray), color, saturation));
    return saturate(color * (luminance * contrast) + 0.5 * (1.0 - contrast));
}

float4 PSGlass(VSOut input) : SV_Target
{
    const float scale = uExtra.x;
    float2 fromCenter = input.pixel - (uSource.xy + uSource.zw) * 0.5;
    float2 position = fromCenter / scale;
    float2 halfSize = (uSource.zw - uSource.xy) * 0.5 / scale;
    float radius = min(uShape.x / scale, min(halfSize.x, halfSize.y));
    float rimWidth = max(4.0, min(uGlassA.z, min(2.0 * halfSize.x, 2.0 * halfSize.y) * uGlassA.y));
    // bend direction from a rounder box
    float bendRadius = min(max(radius, rimWidth), min(halfSize.x, halfSize.y));
    float2 normal, trueNormal;
    BoxDistanceNormal(position, halfSize, bendRadius, normal);
    float inside = -BoxDistanceNormal(position, halfSize, radius, trueNormal);
    float shapeCoverage = uExtra.y > 0.5 ? 1.0 : saturate(inside * scale + 0.5);
    float clipCoverage = ClipCoverage(input.pixel);
    float coverage = shapeCoverage * clipCoverage;

    // derivatives stay outside every branch
    // fine ones keep left and right corners equal
    float2 footprintShift = -normal * RimShift(saturate(inside / rimWidth), rimWidth, rimWidth * uGlassA.x);
    if (uGlassA.w != 1.0)
        footprintShift += -position * (1.0 - 1.0 / uGlassA.w);
    float2 backdropPixel = input.pixel + uBackdrop.xy;
    float2 footprintRead = backdropPixel + footprintShift * scale;
    float2 gradientX = ddx_fine(footprintRead), gradientY = ddy_fine(footprintRead);
    float major = max(length(gradientX), length(gradientY));
    // a normal seam must not smear the pyramid
    float gradientLimit = 48.0 / max(48.0, major);
    gradientX *= gradientLimit;
    gradientY *= gradientLimit;
    major *= gradientLimit;

    float shadow = 0.0;
    [branch] if (uShadow.x > 0.0)
    {
        float2 shadowNormal;
        float shadowDistance = BoxDistanceNormal(position - float2(0.0, uShadow.y), halfSize, radius, shadowNormal);
        float fade = saturate(shadowDistance / max(uShadow.z, 0.01));
        shadow = uShadow.x * (1.0 - fade * fade * (3.0 - 2.0 * fade)) * (1.0 - shapeCoverage) * clipCoverage;
    }

    float3 result = 0;
    if (coverage > 0.0)
    {
        float thickness = rimWidth * uGlassA.x;
        float depth = saturate(inside / rimWidth);
        float2 shift = -normal * RimShift(depth, rimWidth, thickness);
        if (uGlassA.w != 1.0)
            shift += -position * (1.0 - 1.0 / uGlassA.w);
        // sharper level on the outer ring
        float edgeFrost = lerp(uGlassD.y, 1.0, smoothstep(0.0, 1.0, depth));
        float lod = SigmaToLod(uGlassB.y * scale) * edgeFrost;
        float3 color;
        if (uGlassB.x == 0.0)
        {
            color = TapSmooth(backdropPixel + shift * scale, gradientX, gradientY, major, lod);
        }
        else
        {
            float3 dispersion = float3(1.0 + uGlassB.x, 1.0, 1.0 - uGlassB.x);
            color.r = TapSmooth(backdropPixel + shift * (dispersion.r * scale), gradientX, gradientY, major, lod).r;
            color.g = TapSmooth(backdropPixel + shift * (dispersion.g * scale), gradientX, gradientY, major, lod).g;
            color.b = TapSmooth(backdropPixel + shift * (dispersion.b * scale), gradientX, gradientY, major, lod).b;
        }
        color = Grade(color * uGlassD.z, uGlassB.z, uGlassB.w, uGlassC.x);
        color = lerp(color, uTint.rgb, uTint.a);

        float lightAngle = radians(uGlassD.x);
        float facing = dot(normal, float2(cos(lightAngle), sin(lightAngle)));
        float lit = pow(max(0.0, facing), 1.6);
        float backLit = pow(max(0.0, -facing), 2.2) * 0.55;
        float insidePixels = inside * scale;
        float lineWidth = max(uGlassC.z * scale, 1.0);
        float glowReach = 0.55 * rimWidth * scale;
        float edgeCoverage = saturate(insidePixels + 1.0);
        float rimLine = exp(-(insidePixels / lineWidth) * (insidePixels / lineWidth)) * (0.22 + 0.78 * (lit + backLit));
        float glow = exp(-insidePixels / glowReach) * 0.22 * (lit + 0.6 * backLit);
        float light = min(1.0, (rimLine + glow) * edgeCoverage * uGlassC.y);
        float darkOffset = (insidePixels - 1.6 * lineWidth) / (0.9 * lineWidth);
        float shade = exp(-darkOffset * darkOffset) * uGlassC.w * edgeCoverage * (1.0 - lit);
        color = lerp(color, float3(1, 1, 1), light);
        color = lerp(color, float3(0, 0, 0), shade);
        result = lerp(color, uColor.rgb, uColor.a);
    }

    float opacity = uShape.z;
    return float4(result * (coverage * opacity), (coverage + shadow) * opacity);
}

// level from the squeeze |1 + d(shift)/d(depth)|
float4 PSLens(VSOut input) : SV_Target
{
    const float scale = uExtra.x;
    float2 position = (input.pixel - (uSource.xy + uSource.zw) * 0.5) / scale;
    float2 halfSize = (uSource.zw - uSource.xy) * 0.5 / scale;
    float shortHalf = min(halfSize.x, halfSize.y);
    float radius = min(uShape.x / scale, shortHalf);
    float rimWidth = max(1.0, min(uGlassA.y, 2.0 * shortHalf * uGlassA.z));
    float thickness = rimWidth * uGlassA.x;
    float bendRadius = min(max(radius, rimWidth), shortHalf);
    float2 normal, trueNormal;
    BoxDistanceNormal(position, halfSize, bendRadius, normal);
    float inside = -BoxDistanceNormal(position, halfSize, radius, trueNormal);
    float coverage = saturate(inside * scale + 0.5);
    float clipCoverage = ClipCoverage(input.pixel);
    float opacity = uShape.z;

    float shadow = 0.0;
    if (uShadow.x > 0.0)
    {
        float2 shadowNormal;
        float shadowDistance = BoxDistanceNormal(position - float2(0.0, uShadow.y), halfSize, radius, shadowNormal);
        // written out, Logistic rounds differently
        float sigma = max(uShadow.z * 0.5, 0.01);
        float falloff = 1.0 + exp(clamp(1.702 * shadowDistance / sigma, -30.0, 30.0));
        shadow = uShadow.x / falloff * (1.0 - coverage) * clipCoverage * opacity;
    }

    float lensCoverage = coverage * clipCoverage * opacity;
    float3 result = 0;
    if (lensCoverage > 0.0)
    {
        float depth = saturate(inside / rimWidth);
        float2 shift = -normal * RimShift(depth, rimWidth, thickness) - position * (1.0 - 1.0 / uGlassA.w);
        float here = max(depth, 0.002), next = min(here + 0.02, 1.0);
        float rimSlope = (RimShift(next, rimWidth, thickness) - RimShift(here, rimWidth, thickness))
            / (max(next - here, 1e-4) * rimWidth);
        float squeeze = max(1.0, abs(1.0 + rimSlope));
        float lod = min(SigmaToLod(uGlassB.x * scale) + 0.5 * log2(squeeze), uGlassD.w);
        float2 uv = (input.pixel + uBackdrop.xy + shift * scale) / uBackdrop.zw;
        float3 color = tImage.SampleLevel(sLinear, uv, lod).rgb * uGlassD.z;

        color = Grade(color, uGlassB.y, uGlassB.z, uGlassB.w);
        color = saturate(color * uGlassC.x);
        color = lerp(color, uTint.rgb, uTint.a);

        float lightAngle = radians(uGlassC.w);
        float facing = dot(normal, float2(cos(lightAngle), sin(lightAngle)));
        float lit = pow(max(0.0, facing), 1.6);
        float backLit = pow(max(0.0, -facing), 1.6);
        float insidePixels = inside * scale;
        float lineWidth = max(0.9 * scale, 1.0);
        float edgeCoverage = saturate(insidePixels + 1.0);
        float lineOffset = (insidePixels - 0.8 * lineWidth) / lineWidth;
        float edgeLine = exp(-lineOffset * lineOffset) * (0.25 + 0.75 * lit);
        float glow = exp(-insidePixels / (0.5 * rimWidth * scale)) * 0.2 * lit;
        color = lerp(color, float3(1, 1, 1), min(1.0, (edgeLine + glow) * edgeCoverage * uGlassC.y));
        float darkOffset = (insidePixels - 2.4 * lineWidth) / (1.2 * lineWidth);
        color = lerp(color, float3(0, 0, 0), exp(-darkOffset * darkOffset) * backLit * edgeCoverage * uGlassC.z);
        result = lerp(color, uColor.rgb, uColor.a);
    }
    return float4(result * lensCoverage, lensCoverage + shadow * (1.0 - lensCoverage));
}
