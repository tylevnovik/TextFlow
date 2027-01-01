// TextFlow Windows corner profile. v is the mirrored point relative to the
// corner centre. For a unit direction u let a = u.x^2*u.y^2.
// F(v) = |v| * (1 - a/2 + a^2/2). Near (x,0), x > 0, this is
// x + 9*y^4/(8*x^3) + O(y^6). The straight edge therefore joins with
// matching tangent, curvature and curvature derivative (G3).
// At 45 degrees F/|v| = 29/32. Extend the tangent run to preserve the
// old diagonal inset where space permits. A circular control stays round.
bool tf_disc(float2 half_size, float r) {
    return abs(half_size.x-half_size.y) < .51 && r >= min(half_size.x,half_size.y)-.01;
}
float tf_run(float2 half_size, float r) {
    return min(r * 1.333, min(half_size.x,half_size.y));
}
float tf_corner(float2 v, float r, bool disc, out float2 normal) {
    if (min(v.x,v.y) <= 0.) {
        normal = v.x > v.y ? float2(1.,0.) : float2(0.,1.);
        return max(v.x,v.y)-r;
    }
    float len = max(length(v), .00001);
    float2 u = v / len;
    float2 sq = u*u;
    float a = disc ? 0. : sq.x*sq.y;
    float f = 1. + .5*a*(a-1.);
    float2 gradient = disc ? u : u*(f+(2.*a-1.)*(sq.yx-2.*a));
    float inv = rsqrt(max(.00001,dot(gradient,gradient)));
    normal = gradient*inv;
    // First-order signed distance keeps pixel coverage and strokes even.
    return (len*f-r)*inv;
}
float tf_sdf(float2 v, float r, bool disc) {
    float2 unused;
    return tf_corner(v,r,disc,unused);
}
