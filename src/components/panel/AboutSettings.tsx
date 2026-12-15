// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * About: the legal notices the AGPL asks an interactive program to show
 * (copyright, no warranty, the license and where the source is), the
 * notices of the DNG patent license and libjpeg-turbo, trademarks, and the
 * credits for the projects, data and models Rawtonic uses.
 */
import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { getVersion } from '@tauri-apps/api/app';
import { invoke } from '@tauri-apps/api/core';
import { open } from '@tauri-apps/plugin-shell';
import { Invokes } from '../ui/AppProperties';
import Text from '../ui/Text';
import { TextVariants } from '../../types/typography';

export const SOURCE_URL = 'https://github.com/rawtonic-app/rawtonic';
const COMMIT: string | undefined = import.meta.env.VITE_RAWTONIC_COMMIT;

interface Credit {
  name: string;
  url: string;
  what: string;
  license: string;
}

export const CREDITS: Credit[] = [
  {
    name: 'Tauri bundler',
    url: 'https://github.com/tauri-apps/tauri',
    what: 'Windows NSIS installer template, adapted for side-by-side per-user and all-users installs.',
    license: 'MIT'
  },
  {
    name: 'Tauri updater plugin',
    url: 'https://github.com/tauri-apps/plugins-workspace',
    what: 'Install update: fetches the release manifest and package, checks its signature and replaces the macOS app.',
    license: 'Apache-2.0 OR MIT'
  },
  {
    name: 'naga',
    url: 'https://github.com/gfx-rs/wgpu',
    what: "wgpu's shader translator, with a Rawtonic correction so Direct3D 12's shader compiler accepts its HLSL.",
    license: 'MIT OR Apache-2.0; Rawtonic correction: AGPL-3.0-or-later'
  },
  {
    name: 'wgpu-hal',
    url: 'https://github.com/gfx-rs/wgpu',
    what: "wgpu's graphics backends, with Rawtonic changes so OpenGL offers as many textures per shader as the driver has and waits for long shader compiles, and Metal logs GPU work the driver aborts.",
    license: 'MIT OR Apache-2.0; Rawtonic change: AGPL-3.0-or-later'
  },
  {
    name: 'kamadak-exif',
    url: 'https://github.com/kamadak/exif-rs',
    what: 'EXIF reading, with a Rawtonic correction that accepts HEIF EXIF items over 64 KiB.',
    license: 'BSD-2-Clause; Rawtonic correction: AGPL-3.0-or-later'
  },
  {
    name: 'trash',
    url: 'https://github.com/ArturKovacs/trash',
    what: "System Trash on Windows and Linux, with a Rawtonic change so Linux's Trash moves a file only on its own drive and never copies it to another.",
    license: 'MIT; Rawtonic change: AGPL-3.0-or-later'
  },
  {
    name: 'SQLite / rusqlite',
    url: 'https://github.com/rusqlite/rusqlite',
    what: 'Library database, with a Rawtonic Windows WAL locking correction.',
    license: 'SQLite: public domain; bindings: MIT; Rawtonic correction: AGPL-3.0-or-later'
  },
  {
    name: 'cyrb53',
    url: 'https://github.com/bryc/code/blob/master/jshash/experimental/cyrb53.js',
    what: "String hash by bryc that names a mask bitmap's content between the editor and the renderer.",
    license: 'Public domain'
  },
  {
    name: 'RapidRAW',
    url: 'https://github.com/CyberTimon/RapidRAW',
    what: "The open-source RAW editor by Timon Käch that Rawtonic's editor derives from (commit a82251f); the hot and dead photosite test of new edits and parts of the photo merges (panorama point search, HDR ghost test) are ported from RapidRAW v1.7.1.",
    license: 'AGPL-3.0'
  },
  {
    name: 'rawler',
    url: 'https://github.com/dnglab/dnglab',
    what: 'RAW decoding (dnglab, via RapidRAW-DngLab), with Rawtonic patches; Sony ARW 6 ported from LibRaw.',
    license: 'LGPL-2.1'
  },
  {
    name: 'Jiff / Unicode CLDR',
    url: 'https://github.com/BurntSushi/jiff',
    what: 'Windows time zone names mapped to IANA identifiers.',
    license: 'Jiff table: MIT, CLDR data: Unicode-3.0'
  },
  {
    name: 'ring',
    url: 'https://github.com/briansmith/ring',
    what: 'Signing of provenance (C2PA) manifests in exports: ECDSA, RSA-PSS and Ed25519 signatures, SHA-256.',
    license: 'Apache-2.0 AND ISC'
  },
  {
    name: 'p12-keystore / RustCrypto',
    url: 'https://github.com/ancwrd1/p12-keystore',
    what: 'Opening the PKCS#12 certificate file a provenance signing certificate is imported from.',
    license: 'MIT OR Apache-2.0'
  },
  {
    name: 'x509-parser',
    url: 'https://github.com/rusticata/x509-parser',
    what: 'Reading signing certificates (signer, validity, allowed uses).',
    license: 'MIT OR Apache-2.0'
  },
  {
    name: 'Lensfun database',
    url: 'https://lensfun.github.io/',
    what: 'Lens profiles for automatic lens correction (data only; no Lensfun code).',
    license: 'CC BY-SA 3.0'
  },
  {
    name: 'NIST skin reflectance data',
    url: 'https://doi.org/10.6028/jres.122.026',
    what: "The vectorscope's skin range: two hue angles and a saturation limit Rawtonic computed from the measured skin of 100 people (Cooksey, Allen and Tsai, NIST); the data itself is not included.",
    license: 'NIST public data'
  },
  {
    name: 'spektrafilm',
    url: 'https://github.com/andreavolpato/spektrafilm',
    what: 'Film emulation LUTs by Andrea Volpato (renamed, contents unchanged).',
    license: 'CC BY-SA 4.0'
  },
  {
    name: 'NegPy',
    url: 'https://github.com/marcinz606/NegPy',
    what: 'Inspiration for the negative conversion.',
    license: 'GPL-3.0'
  },
  {
    name: 'darktable',
    url: 'https://github.com/darktable-org/darktable',
    what: 'Reference implementations that guided parts of the inherited editor.',
    license: 'GPL-3.0'
  },
  {
    name: 'SAM 2',
    url: 'https://github.com/facebookresearch/sam2',
    what: 'Click and box masks (SAM 2.1 Hiera-T, Meta).',
    license: 'Apache-2.0'
  },
  {
    name: 'BiRefNet',
    url: 'https://github.com/ZhengPeng7/BiRefNet',
    what: 'Subject and background masks (Peng Zheng et al.).',
    license: 'MIT'
  },
  {
    name: 'ConvNeXt UperNet',
    url: 'https://github.com/facebookresearch/ConvNeXt',
    what: 'Sky and Landscape masks (Meta, ADE20K).',
    license: 'MIT'
  },
  {
    name: 'Depth Anything 3 Base',
    url: 'https://github.com/ByteDance-Seed/Depth-Anything-3',
    what: 'Relative scene geometry and camera estimation for Relight (ByteDance Seed).',
    license: 'Apache-2.0'
  },
  {
    name: 'DAViD',
    url: 'https://github.com/microsoft/DAViD',
    what: 'Surface normals of people for Relight (Microsoft).',
    license: 'MIT'
  },
  {
    name: 'Depth Anything V2 Small',
    url: 'https://github.com/DepthAnything/Depth-Anything-V2',
    what: 'Depth masks.',
    license: 'Apache-2.0'
  },
  {
    name: 'YuNet',
    url: 'https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet',
    what: 'Finds faces for People masks (Shiqi Yu et al.).',
    license: 'MIT'
  },
  {
    name: 'MediaPipe Face Mesh V2 and selfie segmentation',
    url: 'https://ai.google.dev/edge/mediapipe/solutions/vision/face_landmarker',
    what: 'Face landmarks, Relight mesh topology, and skin, hair and clothes for People masks (Google).',
    license: 'Apache-2.0'
  },
  {
    name: 'EasyPortrait face parsing (FPN + ResNet-50)',
    url: 'https://github.com/hukenovs/easyportrait',
    what: 'Eye openings and teeth for the face retouch (SberDevices: A. Kapitanov, K. Kvanchiani, E. Petrova, K. Efremyan, A. Sautin). Changed: converted to ONNX and Core ML, published under CC BY-SA 4.0.',
    license: 'CC BY-SA 4.0'
  },
  {
    name: 'SigLIP 2',
    url: 'https://huggingface.co/google/siglip2-base-patch16-224',
    what: 'Automatic keywords (Google).',
    license: 'Apache-2.0'
  },
  {
    name: 'Nonlocal MatchFilter',
    url: 'https://github.com/MIA-UIB/nonlocal-matchfilter',
    what: 'AI Denoise on the RAW mosaic.',
    license: 'MIT'
  },
  {
    name: 'RawNIND (Raw Natural Image Noise Dataset)',
    url: 'https://doi.org/10.14428/DVN/DEQCIM',
    what: 'Training images of the Fast AI Denoise network, which Rawtonic trained from MatchFilter, and of the X-Trans AI Denoise network, which Rawtonic trained on its X-Trans pairs (B. Brummer, C. De Vleeschouwer, UCLouvain). Both networks are published under CC BY-SA 4.0.',
    license: 'CC BY-SA 4.0'
  },
  {
    name: 'MI-GAN',
    url: 'https://github.com/Picsart-AI-Research/MI-GAN',
    what: 'Object removal (Picsart AI Research).',
    license: 'MIT'
  },
  {
    name: 'Moebius',
    url: 'https://github.com/hustvl/Moebius',
    what: 'Removal of large objects (Huazhong University of Science and Technology, vivo AI Lab).',
    license: 'Apache-2.0'
  },
  {
    name: 'SDXL-VAE-FP16-Fix',
    url: 'https://huggingface.co/madebyollin/sdxl-vae-fp16-fix',
    what: "Image encoder and decoder of Moebius (madebyollin, from Stability AI's SDXL VAE).",
    license: 'MIT'
  },
  {
    name: '2xBHI_small_compact_pretrain',
    url: 'https://github.com/Phhofm/models/releases/tag/2xBHI_small_compact_pretrain',
    what: 'Super Resolution at export (Philip Hofmann). Changed: converted to ONNX and Core ML, averaging four rotations of each tile (sequentially in the CPU conversion, a single pass without the average in the Fast conversions; fp16 weights and computation in the GPU conversion).',
    license: 'CC BY 4.0'
  },
  {
    name: 'ONNX Runtime',
    url: 'https://github.com/microsoft/onnxruntime',
    what: "Runs the AI models, on Windows and Linux also on the GPU through its WebGPU plugin (Microsoft). Changed: on Apple silicon Macs, Linux and Windows x64 built by Rawtonic from its source without Microsoft's telemetry.",
    license: 'MIT'
  },
  {
    name: 'Dawn',
    url: 'https://dawn.googlesource.com/dawn',
    what: "WebGPU for the AI models on Windows and Linux, inside ONNX Runtime's WebGPU plugin (Google).",
    license: 'BSD-3-Clause'
  },
  {
    name: 'DirectX Shader Compiler',
    url: 'https://github.com/microsoft/DirectXShaderCompiler',
    what: "On Windows, Microsoft's shader compiler (dxcompiler.dll, dxil.dll), with which ONNX Runtime's WebGPU plugin runs the AI models on the GPU (Microsoft).",
    license: 'University of Illinois/NCSA (dxcompiler.dll), Microsoft Software License Terms (dxil.dll)'
  },
  {
    name: 'Microsoft Visual C++ runtime',
    url: 'https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist',
    what: 'On Windows, the C++ runtime libraries ONNX Runtime needs, bundled beside it (Microsoft).',
    license: 'Microsoft Visual Studio license terms (Distributable Code)'
  },
  {
    name: 'libgphoto2',
    url: 'http://www.gphoto.org/proj/libgphoto2/',
    what: 'Tethered shooting: talks to the camera over USB, in a separate helper process (with libltdl, and libusb on Linux; linked dynamically). On macOS through ImageCaptureCore.',
    license: 'LGPL-2.1-or-later'
  },
  {
    name: 'libgphoto2 Rust bindings',
    url: 'https://github.com/CyberTimon/libgphoto2-rs',
    what: "The tether helper's bindings to libgphoto2 (RapidRAW's fork of vibe-libgphoto2-rs).",
    license: 'MIT OR Apache-2.0'
  },
  {
    name: 'libjpeg-turbo',
    url: 'https://libjpeg-turbo.org/',
    what: 'JPEG export.',
    license: 'IJG, BSD-3-Clause, zlib'
  },
  {
    name: 'jxl-oxide',
    url: 'https://github.com/tirr-c/jxl-oxide',
    what: 'Opens JPEG XL files (Wonwoo Choi), with a Rawtonic correction for empty Modular streams.',
    license: 'MIT OR Apache-2.0'
  },
  {
    name: 'zune-jpegxl',
    url: 'https://github.com/etemesi254/zune-image',
    what: 'Lossless JPEG XL export (Caleb Etemesi).',
    license: 'MIT OR Apache-2.0 OR Zlib'
  },
  {
    name: 'moxcms',
    url: 'https://github.com/awxkee/moxcms',
    what: 'Reads the ICC profiles embedded in JPEG, PNG, TIFF, WebP and AVIF sources.',
    license: 'BSD-3-Clause OR Apache-2.0'
  },
  {
    name: 'rav1d',
    url: 'https://github.com/memorysafety/rav1d',
    what: 'Decodes AVIF sources (the Rust port of dav1d).',
    license: 'BSD-2-Clause'
  },
  {
    name: 'avif-parse',
    url: 'https://github.com/kornelski/avif-parse',
    what: 'Reads the AVIF container.',
    license: 'MPL-2.0'
  },
  {
    name: 'NumPy',
    url: 'https://numpy.org/',
    what: 'Development tool only, not in the app: array maths of the real-photo test gate (scripts/photo-gate.sh).',
    license: 'BSD-3-Clause'
  },
  {
    name: 'OpenCV (opencv-python-headless)',
    url: 'https://github.com/opencv/opencv-python',
    what: 'Development tool only, not in the app: image registration and resizing of the real-photo test gate.',
    license: 'Apache-2.0; wheel packaging MIT; bundled FFmpeg LGPL-2.1-or-later'
  },
  {
    name: 'FLIP (flip-evaluator)',
    url: 'https://github.com/NVlabs/flip',
    what: 'Development tool only, not in the app: image difference column of the real-photo test gate (NVIDIA).',
    license: 'BSD-3-Clause'
  }
];

function Link({ href, children }: { href: string; children: React.ReactNode }) {
  return (
    <a
      href={href}
      onClick={(event) => {
        event.preventDefault();
        void open(href);
      }}
      className="font-semibold text-accent hover:underline"
    >
      {children}
    </a>
  );
}

export default function AboutSettings() {
  const { t } = useTranslation();
  const creditDescriptions = t('settings.about.creditDescriptions', { returnObjects: true }) as Record<string, string>;
  const [version, setVersion] = useState<string | null>(null);
  const [licenses, setLicenses] = useState<string | null>(null);
  const showLicenses = () => {
    invoke<string>(Invokes.ThirdPartyLicenses)
      .then(setLicenses)
      .catch((error) => setLicenses(String(error)));
  };
  useEffect(() => {
    getVersion()
      .then(setVersion)
      .catch(() => setVersion(null));
  }, []);

  return (
    <>
      <div className="pref-section">
        <Text as="h2" variant={TextVariants.title} className="pref-section-title">
          Rawtonic {version ?? ''}
        </Text>
        <div className="space-y-3">
          <Text>{t('settings.about.copyright')}</Text>
          <Text>
            {t('settings.about.licenseIntro')} <strong>{t('settings.about.noWarranty')}</strong>
            {t('settings.about.licenseAfter')} <Link href="https://www.gnu.org/licenses/agpl-3.0.html">GNU AGPL</Link>{' '}
            {t('settings.about.licenseEnd')}
          </Text>
          <Text>
            {t('settings.about.source')} <Link href={SOURCE_URL}>{SOURCE_URL}</Link>
            {COMMIT ? ` (${t('settings.about.build')}: ${COMMIT})` : ''}
          </Text>
          <Text>This product includes DNG technology under license by Adobe.</Text>
          <Text>{t('settings.about.jpeg')}</Text>
          <Text>{t('settings.about.trademarks')}</Text>
          <Text>{t('settings.about.privacy')}</Text>
        </div>
      </div>
      <div className="pref-section">
        <Text as="h2" variant={TextVariants.title} className="pref-section-title">
          {t('settings.about.credits')}
        </Text>
        <Text className="mb-4">{t('settings.about.creditsIntro')}</Text>
        <Text as="ul" className="space-y-3 list-disc ml-5 pl-1">
          {CREDITS.map((credit) => (
            <li key={credit.name}>
              <Link href={credit.url}>{credit.name}</Link>:{' '}
              {(typeof creditDescriptions === 'object' && creditDescriptions?.[credit.name]) || credit.what} (
              {credit.license})
            </li>
          ))}
        </Text>
      </div>
      <div className="pref-section">
        <Text as="h2" variant={TextVariants.title} className="pref-section-title">
          {t('settings.about.licenses')}
        </Text>
        {licenses === null ? (
          <button type="button" className="text-accent hover:underline" onClick={showLicenses}>
            {t('settings.about.showLicenses')}
          </button>
        ) : (
          <pre
            aria-label={t('settings.about.licenseTexts')}
            className="max-h-[480px] overflow-auto whitespace-pre-wrap text-xs"
          >
            {licenses}
          </pre>
        )}
      </div>
    </>
  );
}
