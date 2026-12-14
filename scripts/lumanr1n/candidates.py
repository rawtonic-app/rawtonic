"""Fundamental Luma-NR replacement candidates + Luminance-Guided Chroma-NR for LUMANR1N.

All algorithms are clean, original implementations of classic signal-processing methods
(Yu & Sapiro DCT denoising, Buades NLM, Dabov BM3D collaborative 3D WHT+DCT,
Knaus-Zwicker/Pierazzo Dual-Domain DA3D, He Guided Filter).
All run in Variance-Stabilized Transform (VST) space using a blind per-image noise model
(brightness noise profile + 8x8 colored DCT noise PSD).
"""
import cv2
import numpy as np


def _dct8_matrix() -> np.ndarray:
    """Orthonormal 8x8 DCT-II matrix D (C = D @ X @ D.T)."""
    n = np.arange(8, dtype=np.float64)
    k = np.arange(8, dtype=np.float64)[:, None]
    D = np.cos(np.pi * (2.0 * n + 1.0) * k / 16.0)
    D[0, :] *= np.sqrt(1.0 / 8.0)
    D[1:, :] *= np.sqrt(2.0 / 8.0)
    return D.astype(np.float32)


DCT8 = _dct8_matrix()
DCT8_T = np.ascontiguousarray(DCT8.T)


def _gauss(x: np.ndarray, s: float) -> np.ndarray:
    return cv2.GaussianBlur(x, (0, 0), s) if s > 0 else x


class NoiseModelVST:
    """Blind brightness-dependent VST + 8x8 colored DCT noise PSD from the noisy image alone."""

    def __init__(self, L: np.ndarray, nbins: int = 12):
        # 1. Empirical brightness-dependent noise profile from finest band b0 = L - G(1.0)
        b0 = L - _gauss(L, 1.0)
        m = _gauss(L, 4.0)
        rms = np.sqrt(np.maximum(cv2.boxFilter(b0 * b0, -1, (15, 15)), 0.0))
        edges = np.quantile(m[::7, ::7], np.linspace(0.02, 0.98, nbins + 1))
        ms, rs = m[::3, ::3].ravel(), rms[::3, ::3].ravel()
        cen, val = [], []
        for i in range(nbins):
            sel = (ms >= edges[i]) & (ms < edges[i + 1])
            if sel.sum() > 400:
                cen.append(float(ms[sel].mean()))
                val.append(float(np.percentile(rs[sel], 10)) / 0.93)
        if not cen:
            cen = [0.0, 100.0]
            s_glob = max(float(np.percentile(rs, 10)) / 0.93, 0.05)
            val = [s_glob, s_glob]
        self.cen = np.array(cen, np.float32)
        self.val = np.array(val, np.float32)

        # Build monotonic VST map u(L) = integral(1 / sigma_b0(L)) so finest band noise ~ 1
        self.x_grid = np.linspace(-5.0, 110.0, 4601, dtype=np.float32)
        s_grid = np.interp(self.x_grid, self.cen, self.val).astype(np.float32)
        s_floor = max(float(np.min(self.val)) * 0.25, 0.02)
        du = 1.0 / np.maximum(s_grid, s_floor)
        u_grid = np.concatenate([[0.0], np.cumsum(0.5 * (du[1:] + du[:-1]) * np.diff(self.x_grid))])
        self.u_grid = u_grid.astype(np.float32)
        self.U = self.fwd(L)

        # 2. Blind 8x8 colored DCT noise PSD in VST space
        self.psd8 = self._estimate_psd8(L, self.U)
        self.sigma_eff = float(np.sqrt(np.mean(self.psd8.ravel()[1:] ** 2)))

    def fwd(self, L: np.ndarray) -> np.ndarray:
        return np.interp(L, self.x_grid, self.u_grid).astype(np.float32)

    def inv(self, U: np.ndarray) -> np.ndarray:
        return np.interp(U, self.u_grid, self.x_grid).astype(np.float32)

    @staticmethod
    def _estimate_psd8(L: np.ndarray, U: np.ndarray) -> np.ndarray:
        """Estimate 8x8 DCT noise std sigma(u, v) in VST space from flattest 32x32 blocks.

        Using 32x32 macro-blocks ranked by mid-scale variance (independent of 8x8 high-freq
        realizations) avoids downward order-statistic bias on individual 8x8 frequencies while
        automatically capturing X-Trans smooth_fine_grain and Bayer demosaic spectral coloring.
        """
        h, w = U.shape
        bh, bw = h // 8, w // 8
        Uc = U[:bh * 8, :bw * 8].reshape(bh, 8, bw, 8).transpose(0, 2, 1, 3)  # (bh, bw, 8, 8)
        Lc = L[:bh * 8, :bw * 8].reshape(bh, 8, bw, 8).transpose(0, 2, 1, 3)

        # Valid unclipped blocks (margin away from borders)
        mm_y, mm_x = max(bh // 20, 1), max(bw // 20, 1)
        valid = np.zeros((bh, bw), dtype=bool)
        valid[mm_y:bh - mm_y, mm_x:bw - mm_x] = True
        l_min = Lc.min(axis=(2, 3))
        l_max = Lc.max(axis=(2, 3))
        valid &= (l_min > 3.0) & (l_max < 95.0)

        # Rank 8x8 blocks by 3x3-smoothed macro-structure energy (low-freq gradient/band 2-6 px)
        L_sm = _gauss(L, 1.5)
        gx = cv2.Sobel(L_sm, cv2.CV_32F, 1, 0)
        gy = cv2.Sobel(L_sm, cv2.CV_32F, 0, 1)
        g2 = cv2.boxFilter(gx * gx + gy * gy, -1, (15, 15))
        g_blk = g2[:bh * 8, :bw * 8].reshape(bh, 8, bw, 8).mean(axis=(1, 3))

        # Select flattest 12% of valid blocks (at least 128 blocks)
        v_idx = np.flatnonzero(valid)
        if len(v_idx) < 64:
            return np.ones((8, 8), np.float32)
        g_v = g_blk.ravel()[v_idx]
        n_keep = max(min(len(v_idx), 128), int(len(v_idx) * 0.12))
        sel_local = np.argpartition(g_v, n_keep - 1)[:n_keep]
        sel_idx = v_idx[sel_local]

        blocks = Uc.reshape(-1, 8, 8)[sel_idx]  # (N, 8, 8)
        # 2D DCT: C = D @ B @ D.T
        C = np.einsum("ij,njk,lk->nil", DCT8, blocks, DCT8, optimize=True)
        # Robust MAD sigma per frequency (1.4826 * median(|C|))
        psd = (1.4826 * np.median(np.abs(C), axis=0)).astype(np.float32)
        psd[0, 0] = 0.0
        # Guard against zero bins
        floor = max(float(np.median(psd.ravel()[1:])) * 0.05, 1e-4)
        psd = np.maximum(psd, floor)
        psd[0, 0] = 0.0
        return psd


def _pad_reflect(U: np.ndarray, pad: int) -> np.ndarray:
    return cv2.copyMakeBorder(U, pad, pad, pad, pad, cv2.BORDER_REFLECT_101)


def _dct8_forward(patches: np.ndarray) -> np.ndarray:
    """patches: (..., 8, 8) -> C: (..., 8, 8)."""
    return (DCT8 @ patches) @ DCT8_T


def _dct8_inverse(C: np.ndarray) -> np.ndarray:
    """C: (..., 8, 8) -> patches: (..., 8, 8)."""
    return (DCT8_T @ C) @ DCT8


def _extract_blocks_strip(Up: np.ndarray, stride: int) -> np.ndarray:
    """Return strided 8x8 view of shape (ny, nx, 8, 8) from 2D contiguous array."""
    H, W = Up.shape
    ny = (H - 8) // stride + 1
    nx = (W - 8) // stride + 1
    sy, sx = Up.strides
    return np.lib.stride_tricks.as_strided(
        Up, shape=(ny, nx, 8, 8), strides=(sy * stride, sx * stride, sy, sx)
    )


def _overlap_add_strip(rec: np.ndarray, w_blk: np.ndarray, out_shape, stride: int):
    """Overlap-add reconstructed blocks rec (ny, nx, 8, 8) with weights w_blk (ny, nx) or (ny, nx, 8, 8)."""
    acc = np.zeros(out_shape, np.float32)
    wacc = np.zeros(out_shape, np.float32)
    ny, nx = rec.shape[:2]
    if w_blk.ndim == 2:
        wrec = rec * w_blk[:, :, None, None]
        for dy in range(8):
            ys = slice(dy, dy + ny * stride, stride)
            for dx in range(8):
                xs = slice(dx, dx + nx * stride, stride)
                acc[ys, xs] += wrec[:, :, dy, dx]
                wacc[ys, xs] += w_blk
    else:
        wrec = rec * w_blk
        for dy in range(8):
            ys = slice(dy, dy + ny * stride, stride)
            for dx in range(8):
                xs = slice(dx, dx + nx * stride, stride)
                acc[ys, xs] += wrec[:, :, dy, dx]
                wacc[ys, xs] += w_blk[:, :, dy, dx]
    return acc, wacc


# =====================================================================
# Candidate A: DCT1 — Sliding 8x8 2D-DCT Thresholding + Sparsity Weight
# =====================================================================
def dct1_vst(U: np.ndarray, psd8: np.ndarray, tau: float = 2.7,
             stride: int = 2, mode: str = "garrote", strip_h: int = 384) -> np.ndarray:
    """Sliding 8x8 DCT thresholding in VST space with colored noise PSD."""
    H, W = U.shape
    pad = 8
    Up = _pad_reflect(U, pad)
    Hp, Wp = Up.shape
    T = (tau * psd8).astype(np.float32)
    T[0, 0] = 0.0
    T2 = T * T
    T4 = T2 * T2

    out = np.empty((H, W), np.float32)
    for y0 in range(0, H, strip_h):
        y1 = min(y0 + strip_h, H)
        sy0 = y0
        sy1 = y1 + 2 * pad
        sub = np.ascontiguousarray(Up[sy0:sy1, :])
        blk = _extract_blocks_strip(sub, stride)  # (ny, nx, 8, 8)
        C = _dct8_forward(blk)
        C2 = C * C
        if mode == "hard":
            keep = (C2 >= T2).astype(np.float32)
            keep[:, :, 0, 0] = 1.0
            Cf = C * keep
            var_kept = keep.sum(axis=(2, 3))
        elif mode == "garrote":
            # Smooth C1 shrinkage: g = max(0, 1 - (T/C)^4) -> near-hard without Gibbs jump
            ratio4 = T4 / np.maximum(C2 * C2, 1e-18)
            g = np.maximum(0.0, 1.0 - ratio4)
            g[:, :, 0, 0] = 1.0
            Cf = C * g
            var_kept = (g * g).sum(axis=(2, 3))
        elif mode == "wiener_self":
            # Smooth empirical shrinkage per coeff: g = max(0, 1 - T2/C2)
            g = np.maximum(0.0, 1.0 - T2 / np.maximum(C2, 1e-12))
            g[:, :, 0, 0] = 1.0
            Cf = C * g
            var_kept = (g * g).sum(axis=(2, 3))
        else:
            raise ValueError(mode)

        w_blk = 1.0 / np.maximum(var_kept, 1.0)
        rec = _dct8_inverse(Cf)
        acc, wacc = _overlap_add_strip(rec, w_blk, sub.shape, stride)
        res = acc / np.maximum(wacc, 1e-8)
        out[y0:y1, :] = res[pad:pad + (y1 - y0), pad:pad + W]
    return out


# =====================================================================
# Candidate B: DCT2W — Two-Stage 8x8 DCT Empirical Wiener (Pilot -> Wiener)
# =====================================================================
def dct2w_vst(U: np.ndarray, psd8: np.ndarray, pilot: np.ndarray = None,
              tau1: float = 2.8, tau2: float = 1.2, stride: int = 2,
              pilot_mode: str = "garrote", strip_h: int = 384) -> np.ndarray:
    """Two-stage 8x8 DCT denoising: DCT1 pilot -> empirical Wiener DCT + inverse-variance agg."""
    if pilot is None:
        pilot = dct1_vst(U, psd8, tau=tau1, stride=stride, mode=pilot_mode, strip_h=strip_h)
    H, W = U.shape
    pad = 8
    Up = _pad_reflect(U, pad)
    Pp = _pad_reflect(pilot, pad)
    N2 = ((tau2 * psd8) ** 2).astype(np.float32)
    N2[0, 0] = 0.0

    out = np.empty((H, W), np.float32)
    for y0 in range(0, H, strip_h):
        y1 = min(y0 + strip_h, H)
        sy0 = y0
        sy1 = y1 + 2 * pad
        sub_u = np.ascontiguousarray(Up[sy0:sy1, :])
        sub_p = np.ascontiguousarray(Pp[sy0:sy1, :])
        bu = _extract_blocks_strip(sub_u, stride)
        bp = _extract_blocks_strip(sub_p, stride)
        Cu = _dct8_forward(bu)
        Cp = _dct8_forward(bp)
        Cp2 = Cp * Cp
        g = Cp2 / np.maximum(Cp2 + N2, 1e-12)
        g[:, :, 0, 0] = 1.0
        Cf = Cu * g
        w_blk = 1.0 / np.maximum((g * g).sum(axis=(2, 3)), 1.0)
        rec = _dct8_inverse(Cf)
        acc, wacc = _overlap_add_strip(rec, w_blk, sub_u.shape, stride)
        res = acc / np.maximum(wacc, 1e-8)
        out[y0:y1, :] = res[pad:pad + (y1 - y0), pad:pad + W]
    return out


# =====================================================================
# Candidate C: NLM_VST — Variance-Stabilized Patch NLM (Zero Self-Bias)
# =====================================================================
def nlm_vst(U: np.ndarray, sigma_eff: float, h_mul: float = 1.0,
            patch_r: int = 1, search_r: int = 5, bias_alpha: float = 0.85,
            self_floor: float = 1e-4) -> np.ndarray:
    """Patch Non-Local Means in VST space with w(p,p) = max(max_{q!=p} w(p,q), self_floor).

    Setting self-weight to max neighbor weight prevents isolated single-pixel noise dots
    from preserving themselves while keeping genuinely bright isolated stars (where all
    neighbors have w << self_floor).
    """
    H, W = U.shape
    pad = search_r + patch_r + 1
    Up = _pad_reflect(U, pad)
    ksize = (2 * patch_r + 1, 2 * patch_r + 1)
    h2 = max((h_mul * sigma_eff) ** 2, 1e-6)
    bias = bias_alpha * 2.0 * (sigma_eff ** 2)

    acc = np.zeros((H, W), np.float32)
    wsum = np.zeros((H, W), np.float32)
    wmax = np.full((H, W), self_floor, np.float32)

    center = Up[pad:pad + H, pad:pad + W]
    for dy in range(-search_r, search_r + 1):
        for dx in range(-search_r, search_r + 1):
            if dx == 0 and dy == 0:
                continue
            shifted = Up[pad + dy:pad + dy + H, pad + dx:pad + dx + W]
            # Compute patch MSE on padded window to avoid border distortion
            diff = Up[pad - patch_r:pad + H + patch_r, pad - patch_r:pad + W + patch_r] - \
                   Up[pad + dy - patch_r:pad + dy + H + patch_r, pad + dx - patch_r:pad + dx + W + patch_r]
            d2_full = cv2.boxFilter(diff * diff, -1, ksize, borderType=cv2.BORDER_REFLECT_101)
            d2 = d2_full[patch_r:patch_r + H, patch_r:patch_r + W]
            w = np.exp(-np.maximum(d2 - bias, 0.0) / h2)
            acc += w * shifted
            wsum += w
            np.maximum(wmax, w, out=wmax)

    acc += wmax * center
    wsum += wmax
    return acc / np.maximum(wsum, 1e-8)


# =====================================================================
# Candidate D: DA3D — Data-Adaptive Dual-Domain Denoising (DCT1 Pilot)
# =====================================================================
def da3d_vst(U: np.ndarray, psd8: np.ndarray, pilot: np.ndarray, sigma_eff: float,
             gamma_r: float = 2.0, gamma_s: float = 3.0, gamma_f: float = 1.2,
             stride: int = 2, strip_h: int = 384) -> np.ndarray:
    """Dual-domain denoising (Knaus-Zwicker / Pierazzo DA3D) on 8x8 overlapping blocks.

    Uses clean DCT1 pilot P for bilateral spatial-range weights, then shrinks the
    windowed residual in 2D-DCT domain against the colored noise PSD.
    """
    H, W = U.shape
    pad = 8
    Up = _pad_reflect(U, pad)
    Pp = _pad_reflect(pilot, pad)

    # Spatial Gaussian kernel on 8x8 centered at (3.5, 3.5)
    yy, xx = np.mgrid[0:8, 0:8].astype(np.float32)
    r2 = (yy - 3.5) ** 2 + (xx - 3.5) ** 2
    w_spat = np.exp(-r2 / (2.0 * gamma_s * gamma_s)).astype(np.float32)  # (8, 8)
    # Aggregation window (smooth Hann-like to eliminate any block grid)
    w_agg = np.exp(-r2 / (2.0 * 2.0 * 2.0)).astype(np.float32)

    inv_2gr2 = 1.0 / (2.0 * (gamma_r * sigma_eff) ** 2 + 1e-12)
    N2 = ((gamma_f * psd8) ** 2).astype(np.float32)
    N2[0, 0] = 0.0

    out = np.empty((H, W), np.float32)
    for y0 in range(0, H, strip_h):
        y1 = min(y0 + strip_h, H)
        sy0 = y0
        sy1 = y1 + 2 * pad
        sub_u = np.ascontiguousarray(Up[sy0:sy1, :])
        sub_p = np.ascontiguousarray(Pp[sy0:sy1, :])
        bu = _extract_blocks_strip(sub_u, stride)  # (ny, nx, 8, 8)
        bp = _extract_blocks_strip(sub_p, stride)

        # Center pilot value = average of central 2x2 pixels of the 8x8 block
        p_cen = 0.25 * (bp[:, :, 3, 3] + bp[:, :, 3, 4] + bp[:, :, 4, 3] + bp[:, :, 4, 4])
        dp = bp - p_cen[:, :, None, None]
        w_range = np.exp(-(dp * dp) * inv_2gr2)
        w = w_range * w_spat[None, None, :, :]
        wsum = np.maximum(w.sum(axis=(2, 3), keepdims=True), 1e-8)

        # Bilateral DC means
        u_bar = (w * bu).sum(axis=(2, 3), keepdims=True) / wsum
        p_bar = (w * bp).sum(axis=(2, 3), keepdims=True) / wsum

        # Windowed residuals (bilateral weight suppresses across-edge jumps!)
        ru = w * (bu - u_bar)
        rp = w * (bp - p_bar)

        # Dual-domain 2D DCT Wiener shrinkage of windowed residual
        Cu = _dct8_forward(ru)
        Cp = _dct8_forward(rp)
        # Expected noise variance of windowed residual scales by mean(w^2)
        w2_mean = (w * w).mean(axis=(2, 3), keepdims=True)
        Cp2 = Cp * Cp
        g = Cp2 / np.maximum(Cp2 + N2[None, None, :, :] * w2_mean, 1e-12)
        rec_res = _dct8_inverse(Cu * g)

        # Reconstruct weighted residual back into pixel space (weighted by w to avoid div-by-0 across edges!)
        # Note: if w_q ~ 1 (same side of edge), rec_res ~ ru_clean, so u_bar + rec_res / max(w, ...)
        # Safe dual-domain aggregation: weight each pixel's contribution by w * w_agg!
        # Then sum(w * w_agg * (u_bar + rec_res / w)) = sum(w_agg * (w * u_bar + rec_res))!
        # That is algebraically EXACT without ANY division by w!
        w_px = w * w_agg[None, None, :, :]
        num_blk = w_agg[None, None, :, :] * (w * u_bar + rec_res)
        # Wait: _overlap_add_strip multiplies rec * w_blk, so pass num_blk / max(w_px, 1e-8) or add directly:
        ny, nx = bu.shape[:2]
        acc = np.zeros(sub_u.shape, np.float32)
        wacc = np.zeros(sub_u.shape, np.float32)
        for dy in range(8):
            ys = slice(dy, dy + ny * stride, stride)
            for dx in range(8):
                xs = slice(dx, dx + nx * stride, stride)
                acc[ys, xs] += num_blk[:, :, dy, dx]
                wacc[ys, xs] += w_px[:, :, dy, dx]
        res = acc / np.maximum(wacc, 1e-8)
        out[y0:y1, :] = res[pad:pad + (y1 - y0), pad:pad + W]
    return out


# =====================================================================
# Candidate E: BM3D_LITE — Collaborative Top-K=4 3D (2D-DCT + 1D-WHT)
# =====================================================================
def bm3d_lite_vst(U: np.ndarray, psd8: np.ndarray, pilot: np.ndarray,
                  tau_w: float = 1.2, stride: int = 3, search_r: int = 6,
                  search_step: int = 2, strip_h: int = 256) -> np.ndarray:
    """GPU-amenable Light BM3D Stage-2 collaborative Wiener filter.

    For each reference 8x8 block (stride 3), finds the K=4 closest 8x8 blocks on the
    clean DCT1 pilot P inside a (2*search_r+1)^2 search window (subsampled by search_step),
    applies 2D-DCT + 4-point 1D Walsh-Hadamard transform, empirical 3D Wiener shrinkage
    against the colored 8x8 noise PSD, inverse 3D transform, and weighted overlap-add.
    """
    H, W = U.shape
    pad = search_r + 8
    Up = _pad_reflect(U, pad)
    Pp = _pad_reflect(pilot, pad)
    N2 = ((tau_w * psd8) ** 2).astype(np.float32)

    offsets = [
        (dy, dx)
        for dy in range(-search_r, search_r + 1, search_step)
        for dx in range(-search_r, search_r + 1, search_step)
        if not (dy == 0 and dx == 0)
    ]

    acc_full = np.zeros(Up.shape, np.float32)
    wacc_full = np.zeros(Up.shape, np.float32)

    # Reference block coordinates inside Up covering [pad-4 .. pad+H-4]
    y_starts = np.arange(pad - 4, pad + H - 4, stride, dtype=np.int32)
    x_starts = np.arange(pad - 4, pad + W - 4, stride, dtype=np.int32)
    nx = len(x_starts)

    # Process in strips of reference block rows
    rows_per_strip = max(strip_h // stride, 8)
    for ry0 in range(0, len(y_starts), rows_per_strip):
        ry1 = min(ry0 + rows_per_strip, len(y_starts))
        ys = y_starts[ry0:ry1]
        ny = len(ys)

        # Bounding box in Up/Pp for this strip of reference blocks
        by0 = int(ys[0])
        by1 = int(ys[-1]) + 8
        bx0 = int(x_starts[0])
        bx1 = int(x_starts[-1]) + 8

        # Extract reference blocks for pilot & noisy: (ny, nx, 8, 8)
        ref_p = np.ascontiguousarray(Pp[by0:by1, bx0:bx1])
        ref_u = np.ascontiguousarray(Up[by0:by1, bx0:bx1])
        bp0 = _extract_blocks_strip(ref_p, stride)  # (ny, nx, 8, 8)
        bu0 = _extract_blocks_strip(ref_u, stride)

        # Track top-3 non-self matches (plus self = K=4)
        best_d = np.full((3, ny, nx), 1e30, np.float32)
        best_dy = np.zeros((3, ny, nx), np.int16)
        best_dx = np.zeros((3, ny, nx), np.int16)

        for dy, dx in offsets:
            cand_p = np.ascontiguousarray(Pp[by0 + dy:by1 + dy, bx0 + dx:bx1 + dx])
            bpc = _extract_blocks_strip(cand_p, stride)
            diff = bp0 - bpc
            mse = (diff * diff).mean(axis=(2, 3))  # (ny, nx)
            # Insert into sorted top-3
            m2 = mse < best_d[2]
            if not m2.any():
                continue
            m1 = mse < best_d[1]
            m0 = mse < best_d[0]
            # Shift down where needed
            s2 = m2 & ~m1
            best_d[2] = np.where(m1, best_d[1], np.where(s2, mse, best_d[2]))
            best_dy[2] = np.where(m1, best_dy[1], np.where(s2, dy, best_dy[2]))
            best_dx[2] = np.where(m1, best_dx[1], np.where(s2, dx, best_dx[2]))
            s1 = m1 & ~m0
            best_d[1] = np.where(m0, best_d[0], np.where(s1, mse, best_d[1]))
            best_dy[1] = np.where(m0, best_dy[0], np.where(s1, dy, best_dy[1]))
            best_dx[1] = np.where(m0, best_dx[0], np.where(s1, dx, best_dx[1]))
            best_d[0] = np.where(m0, mse, best_d[0])
            best_dy[0] = np.where(m0, dy, best_dy[0])
            best_dx[0] = np.where(m0, dx, best_dx[0])

        # Gather the 3 matched blocks for both pilot and noisy
        gy = ys[:, None]  # (ny, 1)
        gx = x_starts[None, :]  # (1, nx)
        dy_grid = np.arange(8, dtype=np.int32)[None, None, :, None]
        dx_grid = np.arange(8, dtype=np.int32)[None, None, None, :]

        Cu_list = [_dct8_forward(bu0)]
        Cp_list = [_dct8_forward(bp0)]
        coords_y = [gy]
        coords_x = [gx]
        for k in range(3):
            ky = gy + best_dy[k]
            kx = gx + best_dx[k]
            coords_y.append(ky)
            coords_x.append(kx)
            bu_k = Up[ky[:, :, None, None] + dy_grid, kx[:, :, None, None] + dx_grid]
            bp_k = Pp[ky[:, :, None, None] + dy_grid, kx[:, :, None, None] + dx_grid]
            Cu_list.append(_dct8_forward(bu_k))
            Cp_list.append(_dct8_forward(bp_k))

        # 1D 4-point orthonormal Walsh-Hadamard transform along K=4
        u0, u1, u2, u3 = Cu_list
        p0, p1, p2, p3 = Cp_list
        hu0 = 0.5 * (u0 + u1 + u2 + u3)
        hu1 = 0.5 * (u0 + u1 - u2 - u3)
        hu2 = 0.5 * (u0 - u1 + u2 - u3)
        hu3 = 0.5 * (u0 - u1 - u2 + u3)

        hp0 = 0.5 * (p0 + p1 + p2 + p3)
        hp1 = 0.5 * (p0 + p1 - p2 - p3)
        hp2 = 0.5 * (p0 - p1 + p2 - p3)
        hp3 = 0.5 * (p0 - p1 - p2 + p3)

        # Empirical 3D Wiener shrinkage against colored PSD N2
        g0 = (hp0 * hp0) / np.maximum(hp0 * hp0 + N2, 1e-12)
        g0[:, :, 0, 0] = 1.0  # preserve group DC
        g1 = (hp1 * hp1) / np.maximum(hp1 * hp1 + N2, 1e-12)
        g2 = (hp2 * hp2) / np.maximum(hp2 * hp2 + N2, 1e-12)
        g3 = (hp3 * hp3) / np.maximum(hp3 * hp3 + N2, 1e-12)

        fu0, fu1, fu2, fu3 = hu0 * g0, hu1 * g1, hu2 * g2, hu3 * g3
        # Group aggregation weight = 1 / (mean kept variance per block)
        var_g = 0.25 * ((g0 * g0).sum(axis=(2, 3)) + (g1 * g1).sum(axis=(2, 3))
                        + (g2 * g2).sum(axis=(2, 3)) + (g3 * g3).sum(axis=(2, 3)))
        w_grp = 1.0 / np.maximum(var_g, 1.0)

        # Inverse 1D WHT (self-inverse!)
        ru0 = _dct8_inverse(0.5 * (fu0 + fu1 + fu2 + fu3))
        ru1 = _dct8_inverse(0.5 * (fu0 + fu1 - fu2 - fu3))
        ru2 = _dct8_inverse(0.5 * (fu0 - fu1 + fu2 - fu3))
        ru3 = _dct8_inverse(0.5 * (fu0 - fu1 - fu2 + fu3))

        # Scatter-add reference block (k=0) and matched blocks (k=1..3)
        # Note: aggregating only k=0 is gather-only (100% GPU race-free, zero atomics!),
        # while aggregating all 4 is classic BM3D. Let's scatter-add all 4 cleanly via np.add.at
        # OR fast strided add for k=0 + optional all-4:
        # Wait: let's support collaborative scatter for all 4!
        recs = [ru0, ru1, ru2, ru3]
        for k in range(4):
            wrec = recs[k] * w_grp[:, :, None, None]
            if k == 0:
                for dy in range(8):
                    ys_s = slice(by0 + dy, by0 + dy + ny * stride, stride)
                    for dx in range(8):
                        xs_s = slice(bx0 + dx, bx0 + dx + nx * stride, stride)
                        acc_full[ys_s, xs_s] += wrec[:, :, dy, dx]
                        wacc_full[ys_s, xs_s] += w_grp
            else:
                ky = coords_y[k]
                kx = coords_x[k]
                # Scatter each (dy, dx) slice
                for dy in range(8):
                    iy = (ky + dy).ravel()
                    for dx in range(8):
                        ix = (kx + dx).ravel()
                        np.add.at(acc_full, (iy, ix), wrec[:, :, dy, dx].ravel())
                        np.add.at(wacc_full, (iy, ix), w_grp.ravel())

    res = acc_full / np.maximum(wacc_full, 1e-8)
    return res[pad:pad + H, pad:pad + W]


def bm3d_gather_vst(U: np.ndarray, psd8: np.ndarray, pilot: np.ndarray,
                    tau_w: float = 1.2, stride: int = 2, search_r: int = 6,
                    search_step: int = 2, strip_h: int = 256) -> np.ndarray:
    """Gather-only (GPU atomic-free!) Light BM3D Stage-2 collaborative Wiener filter.

    Identical 3D collaborative WHT+DCT Wiener shrinkage on top-K=4 blocks, but aggregates
    only the reference block k=0 (overlap-add with stride 2 = 16x overlap, zero atomics!).
    """
    H, W = U.shape
    pad = search_r + 8
    Up = _pad_reflect(U, pad)
    Pp = _pad_reflect(pilot, pad)
    N2 = ((tau_w * psd8) ** 2).astype(np.float32)

    offsets = [
        (dy, dx)
        for dy in range(-search_r, search_r + 1, search_step)
        for dx in range(-search_r, search_r + 1, search_step)
        if not (dy == 0 and dx == 0)
    ]

    acc_full = np.zeros(Up.shape, np.float32)
    wacc_full = np.zeros(Up.shape, np.float32)

    y_starts = np.arange(pad - 4, pad + H - 4, stride, dtype=np.int32)
    x_starts = np.arange(pad - 4, pad + W - 4, stride, dtype=np.int32)
    nx = len(x_starts)

    rows_per_strip = max(strip_h // stride, 8)
    for ry0 in range(0, len(y_starts), rows_per_strip):
        ry1 = min(ry0 + rows_per_strip, len(y_starts))
        ys = y_starts[ry0:ry1]
        ny = len(ys)

        by0 = int(ys[0])
        by1 = int(ys[-1]) + 8
        bx0 = int(x_starts[0])
        bx1 = int(x_starts[-1]) + 8

        ref_p = np.ascontiguousarray(Pp[by0:by1, bx0:bx1])
        ref_u = np.ascontiguousarray(Up[by0:by1, bx0:bx1])
        bp0 = _extract_blocks_strip(ref_p, stride)
        bu0 = _extract_blocks_strip(ref_u, stride)

        best_d = np.full((3, ny, nx), 1e30, np.float32)
        best_dy = np.zeros((3, ny, nx), np.int16)
        best_dx = np.zeros((3, ny, nx), np.int16)

        for dy, dx in offsets:
            cand_p = np.ascontiguousarray(Pp[by0 + dy:by1 + dy, bx0 + dx:bx1 + dx])
            bpc = _extract_blocks_strip(cand_p, stride)
            diff = bp0 - bpc
            mse = (diff * diff).mean(axis=(2, 3))
            m2 = mse < best_d[2]
            if not m2.any():
                continue
            m1 = mse < best_d[1]
            m0 = mse < best_d[0]
            s2 = m2 & ~m1
            best_d[2] = np.where(m1, best_d[1], np.where(s2, mse, best_d[2]))
            best_dy[2] = np.where(m1, best_dy[1], np.where(s2, dy, best_dy[2]))
            best_dx[2] = np.where(m1, best_dx[1], np.where(s2, dx, best_dx[2]))
            s1 = m1 & ~m0
            best_d[1] = np.where(m0, best_d[0], np.where(s1, mse, best_d[1]))
            best_dy[1] = np.where(m0, best_dy[0], np.where(s1, dy, best_dy[1]))
            best_dx[1] = np.where(m0, best_dx[0], np.where(s1, dx, best_dx[1]))
            best_d[0] = np.where(m0, mse, best_d[0])
            best_dy[0] = np.where(m0, dy, best_dy[0])
            best_dx[0] = np.where(m0, dx, best_dx[0])

        gy = ys[:, None]
        gx = x_starts[None, :]
        dy_grid = np.arange(8, dtype=np.int32)[None, None, :, None]
        dx_grid = np.arange(8, dtype=np.int32)[None, None, None, :]

        Cu_list = [_dct8_forward(bu0)]
        Cp_list = [_dct8_forward(bp0)]
        for k in range(3):
            ky = gy + best_dy[k]
            kx = gx + best_dx[k]
            bu_k = Up[ky[:, :, None, None] + dy_grid, kx[:, :, None, None] + dx_grid]
            bp_k = Pp[ky[:, :, None, None] + dy_grid, kx[:, :, None, None] + dx_grid]
            Cu_list.append(_dct8_forward(bu_k))
            Cp_list.append(_dct8_forward(bp_k))

        u0, u1, u2, u3 = Cu_list
        p0, p1, p2, p3 = Cp_list
        hu0 = 0.5 * (u0 + u1 + u2 + u3)
        hu1 = 0.5 * (u0 + u1 - u2 - u3)
        hu2 = 0.5 * (u0 - u1 + u2 - u3)
        hu3 = 0.5 * (u0 - u1 - u2 + u3)

        hp0 = 0.5 * (p0 + p1 + p2 + p3)
        hp1 = 0.5 * (p0 + p1 - p2 - p3)
        hp2 = 0.5 * (p0 - p1 + p2 - p3)
        hp3 = 0.5 * (p0 - p1 - p2 + p3)

        g0 = (hp0 * hp0) / np.maximum(hp0 * hp0 + N2, 1e-12)
        g0[:, :, 0, 0] = 1.0
        g1 = (hp1 * hp1) / np.maximum(hp1 * hp1 + N2, 1e-12)
        g2 = (hp2 * hp2) / np.maximum(hp2 * hp2 + N2, 1e-12)
        g3 = (hp3 * hp3) / np.maximum(hp3 * hp3 + N2, 1e-12)

        fu0, fu1, fu2, fu3 = hu0 * g0, hu1 * g1, hu2 * g2, hu3 * g3
        var_g = 0.25 * ((g0 * g0).sum(axis=(2, 3)) + (g1 * g1).sum(axis=(2, 3))
                        + (g2 * g2).sum(axis=(2, 3)) + (g3 * g3).sum(axis=(2, 3)))
        w_grp = 1.0 / np.maximum(var_g, 1.0)
        ru0 = _dct8_inverse(0.5 * (fu0 + fu1 + fu2 + fu3))
        wrec = ru0 * w_grp[:, :, None, None]
        for dy in range(8):
            ys_s = slice(by0 + dy, by0 + dy + ny * stride, stride)
            for dx in range(8):
                xs_s = slice(bx0 + dx, bx0 + dx + nx * stride, stride)
                acc_full[ys_s, xs_s] += wrec[:, :, dy, dx]
                wacc_full[ys_s, xs_s] += w_grp

    res = acc_full / np.maximum(wacc_full, 1e-8)
    return res[pad:pad + H, pad:pad + W]


# =====================================================================
# Addition: Luminance-Guided Chroma NR (Guided Filter 1D & 3D + Multi-Scale)
# =====================================================================
def _box(x: np.ndarray, r: int) -> np.ndarray:
    k = 2 * r + 1
    return cv2.boxFilter(x, -1, (k, k), borderType=cv2.BORDER_REFLECT_101)


def guided_chroma_1d(a_in: np.ndarray, b_in: np.ndarray, L_guide: np.ndarray,
                     r: int = 8, eps: float = 4.0):
    """He et al. 2013 Guided Image Filter on (a, b) guided by denoised luminance L_guide."""
    mL = _box(L_guide, r)
    vL = np.maximum(_box(L_guide * L_guide, r) - mL * mL, 0.0)
    inv_den = 1.0 / (vL + eps)
    outs = []
    for ch in (a_in, b_in):
        mc = _box(ch, r)
        cov = _box(L_guide * ch, r) - mL * mc
        ak = cov * inv_den
        bk = mc - ak * mL
        outs.append(_box(ak, r) * L_guide + _box(bk, r))
    return outs[0], outs[1]


def guided_chroma_3d(a_in: np.ndarray, b_in: np.ndarray, L_guide: np.ndarray,
                     a_coarse: np.ndarray, b_coarse: np.ndarray,
                     r: int = 8, eps_L: float = 4.0, eps_C: float = 16.0):
    """3-channel Guided Filter on (a, b) guided by (L_guide, a_coarse, b_coarse).

    Preserves BOTH luminance-correlated fine colour prints (Kortlek) AND isoluminant
    colour edges (via denoised coarse chroma guide), while averaging flat blotches over
    the full (2r+1)^2 window. O(1) per pixel (box filters + analytical 3x3 Cramer inverse).
    """
    I0, I1, I2 = L_guide, a_coarse, b_coarse
    m0, m1, m2 = _box(I0, r), _box(I1, r), _box(I2, r)
    s00 = np.maximum(_box(I0 * I0, r) - m0 * m0, 0.0) + eps_L
    s11 = np.maximum(_box(I1 * I1, r) - m1 * m1, 0.0) + eps_C
    s22 = np.maximum(_box(I2 * I2, r) - m2 * m2, 0.0) + eps_C
    s01 = _box(I0 * I1, r) - m0 * m1
    s02 = _box(I0 * I2, r) - m0 * m2
    s12 = _box(I1 * I2, r) - m1 * m2

    # Analytical symmetric 3x3 inverse
    c00 = s11 * s22 - s12 * s12
    c01 = s02 * s12 - s01 * s22
    c02 = s01 * s12 - s02 * s11
    c11 = s00 * s22 - s02 * s02
    c12 = s01 * s02 - s00 * s12
    c22 = s00 * s11 - s01 * s01
    det = np.maximum(s00 * c00 + s01 * c01 + s02 * c02, 1e-10)
    inv = 1.0 / det

    outs = []
    for ch in (a_in, b_in):
        mc = _box(ch, r)
        v0 = _box(I0 * ch, r) - m0 * mc
        v1 = _box(I1 * ch, r) - m1 * mc
        v2 = _box(I2 * ch, r) - m2 * mc
        a0 = (c00 * v0 + c01 * v1 + c02 * v2) * inv
        a1 = (c01 * v0 + c11 * v1 + c12 * v2) * inv
        a2 = (c02 * v0 + c12 * v1 + c22 * v2) * inv
        bk = mc - a0 * m0 - a1 * m1 - a2 * m2
        outs.append(_box(a0, r) * I0 + _box(a1, r) * I1 + _box(a2, r) * I2 + _box(bk, r))
    return outs[0], outs[1]


def multiscale_guided_chroma(a_in: np.ndarray, b_in: np.ndarray, L_guide: np.ndarray,
                             r_coarse: int = 16, r_fine: int = 6,
                             eps_L: float = 3.0, eps_C: float = 12.0,
                             coarse_sigma: float = 4.0):
    """Two-stage luminance-guided chroma NR:
      Stage 1: coarse 1D luma-guided filter (r_coarse) kills 4-32 px colour blotches (nClo).
      Stage 2: fine 3D guided filter guided by (L_guide, stage1_a, stage1_b) recovers both
               luma-correlated fine halftone/texture (Kortlek) and isoluminant colour edges.
    """
    a1, b1 = guided_chroma_1d(a_in, b_in, L_guide, r=r_coarse, eps=eps_L * 2.0)
    a_c = _gauss(a1, coarse_sigma)
    b_c = _gauss(b1, coarse_sigma)
    a2, b2 = guided_chroma_3d(a_in, b_in, L_guide, a_c, b_c, r=r_fine, eps_L=eps_L, eps_C=eps_C)
    # Blend coarse blotch-free low-freq with fine edge-preserved detail
    a_out = a1 + (a2 - _gauss(a2, coarse_sigma))
    b_out = b1 + (b2 - _gauss(b2, coarse_sigma))
    return a_out, b_out
