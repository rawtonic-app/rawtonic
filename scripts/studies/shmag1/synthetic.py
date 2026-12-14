# SPDX-License-Identifier: AGPL-3.0-or-later
"""Generate a neutral, Bayer dark step chart and its noisy twin."""
import argparse
from pathlib import Path

import numpy as np
import tifffile


LEVELS = np.array([0, 4, 8, 16, 32, 64, 128, 256])
WB = np.array([2.0, 1.0, 2.8])
READ_NOISE = np.array([10.0, 8.0, 11.0])
SIZE = 768


def make_chart(directory):
    directory.mkdir(parents=True, exist_ok=True)
    cfa = np.array([[0, 1], [1, 2]])
    colors = np.tile(cfa, (SIZE // 2, SIZE // 2))
    levels = np.repeat(LEVELS, SIZE // LEVELS.size)[:, None]
    sensor = levels / WB[colors]
    rng = np.random.default_rng(314159)
    noise = rng.normal(size=sensor.shape) * READ_NOISE[colors]
    black, white = 1024, 16383
    # XYZ to camera coordinates, with camera neutral ratios matching WB.
    xyz_to_rgb = np.array([[3.2404542, -1.5371385, -.4985314],
                           [-.9692660, 1.8760108, .0415560],
                           [.0556434, -.2040259, 1.0572252]])
    matrix = (xyz_to_rgb / WB[:, None]).ravel()

    def ratios(values):
        return tuple(k for v in values for k in (round(v * 10000), 10000))

    tags = [
        (271, 's', 0, 'SHMAG1', True),
        (272, 's', 0, 'Neutral CFA', True),
        (33421, 'H', 2, cfa.shape, True),
        (33422, 'B', 4, tuple(cfa.ravel()), True),
        (50706, 'B', 4, (1, 4, 0, 0), True),
        (50707, 'B', 4, (1, 1, 0, 0), True),
        (50708, 's', 0, 'SHMAG1 Neutral CFA', True),
        (50714, 'H', 1, black, True),
        (50717, 'I', 1, white, True),
        (50721, '2i', 9, ratios(matrix), True),
        (50728, '2I', 3, ratios(1 / WB), True),
        (50778, 'H', 1, 21, True),
    ]
    for name, values in [('clean', sensor), ('noisy', sensor + noise)]:
        path = directory / f'synth-{name}.dng'
        with path.open('xb') as output:
            tifffile.imwrite(output, np.rint(values + black).astype(np.uint16),
                             photometric=32803, metadata=None, extratags=tags)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path)
    make_chart(parser.parse_args().directory)
