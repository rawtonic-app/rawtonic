# X-Trans isolated point clamp (XTDOT2)

This change intentionally updates the pixels of noisy X-Trans photos, including prior edits and re-exports. The pre-1.0 rendering rule in [AGENTS.md](../../AGENTS.md#architecture) applies to intended changes that pass the photo gate and are blessed. The decoder change reduces isolated noise specks and takes effect for all edits under that rule. The changelog tells photographers that older edits may look slightly different.

## Thresholds and controls

The prototype selected the two-stage clamp on a tuning set of seven paired ISO 6400 RawNIND scenes, four separate raw controls, and synthetic star and moiré targets. It froze its parameters before testing 68 other paired RawNIND scenes. The point strength is compared with the second strongest inner neighbour, with a smooth transition over ratios 1.5 to 2.5. The correction starts beyond one local noise standard deviation and tapers off between three and five. The post-demosaic stage scales the quietest quadrant estimate by 1.35 to account for taking the minimum. These are parameters of the frozen candidate. The tests evaluate the whole rule.

The product calibration changed the shared global fade from 0.006–0.012 to 0.009–0.012 in square-root green-pair noise units. On separate controls, ISO 200 point lights measured 0.008845, the ISO 400 control measured 0.003159, the ISO 800 control measured 0.009160, and the ISO 6400 control measured 0.011351. The 0.009 threshold bypassed the two clamp stages on the point-light control and all 9,178 lights stayed within 2 L* of the previous export. The 68 previously held-out pairs were then rerendered with the frozen product parameters. They had already been used to evaluate the prototype.

## Export results

Full-resolution 16-bit TIFF exports on Metal with the release CLI, comparing `d76b862f0` with the product decoder. The off edit disables sharpening and both noise controls. The default edit uses the new-edit settings. False bright dots are detected bright dots without a match within 2 px in the paired low-noise image.

| 68 paired scenes | False bright dots per MP, median | Dark dots per MP, median | Paired median noise change |
| ---------------- | -------------------------------: | -----------------------: | -------------------------: |
| Off              |                     14.49 → 3.91 |            66.08 → 44.77 |                     −1.42% |
| Default          |                    35.01 → 18.21 |            42.36 → 35.45 |                     +0.32% |

Eight Bayer exports had identical SHA-256 hashes. The Mac mini photo gate measured 1,528 validation renders and 610 check renders. Only the 17 edits each of c017 (Fujifilm X-H1) and c162 (Fujifilm X70) changed hashes. Both splits passed without errors or warnings. The validation baseline carries forward the existing metrics for the 1,494 byte-identical renders and records the new measurements for the 34 changed renders.

Very narrow synthetic stars at ISO 6400 can lose peak brightness. At FWHM 1.0 and 1.3 px, median peak contrast in the default edit fell from 23.90 to 13.87 and from 33.81 to 25.19. At 1.8, 2.5 and 3.5 px, both edits retained at least 99.28% of median peak brightness. A real high-ISO X-Trans point-star exposure remains to be tested.

The fixture-free CPU unit test `xtrans_point_clamp_preserves_star_peaks_and_trail_contrast` uses the study's shot/read noise model and a fixed seed. It compares both clamp stages enabled with the same demosaic and fine-grain smoothing without the clamp. Median star peak and mean trail contrast are measured above the local sky in square-root luminance, as a proxy for the study's exported L*. The test requires 99% retention for the wider stars and the trail, and guards against further major loss for the two narrowest widths with a 50% floor.
