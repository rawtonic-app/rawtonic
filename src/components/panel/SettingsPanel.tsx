import { useEffect, useId, useMemo, useRef, useState } from 'react';
import {
  Cpu,
  ExternalLink as ExternalLinkIcon,
  Info,
  Trash2,
  Plus,
  X,
  SlidersHorizontal,
  SlidersVertical,
  Palette,
  Keyboard,
  Bookmark,
  Images,
  HardDrive,
  Camera
} from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { relaunch } from '@tauri-apps/plugin-process';
import { motion, AnimatePresence, LayoutGroup } from 'framer-motion';
import Button from '../ui/Button';
import ConfirmModal from '../modals/ConfirmModal';
import Dropdown, { OptionItem } from '../ui/Dropdown';
import Switch from '../ui/Switch';
import Input from '../ui/Input';
import Slider from '../ui/Slider';
import SettingItem from './SettingItem';
import { useTranslation } from 'react-i18next';
import type { ParseKeys } from 'i18next';
import { interfaceShade } from '../../utils/themes';
import { AppSettings, Invokes, MyLens } from '../ui/AppProperties';
import {
  comboKeyLabels,
  conflictingActions,
  KeybindDefinition,
  KEYBIND_DEFINITIONS,
  isSliderKeyAction,
  validSliderKeyCombo,
  KEYBIND_SECTIONS,
  normalizeCombo
} from '../../utils/keyboardUtils';
import { revealKey, KEYBIND_REVEAL } from '../../utils/platformLabels';
import Text from '../ui/Text';
import AboutSettings from './AboutSettings';
import PreviewSettings from './PreviewSettings';
import StorageSettings from './StorageSettings';
import PrefSegments from './PrefSegments';
import UpdateSettings from './UpdateSettings';
import CrashReportSettings from './CrashReportSettings';
import GpuBackendState from './GpuBackendState';
import UsageStatsSettings from './UsageStatsSettings';
import MonitorProfileSettings from './MonitorProfileSettings';
import TetheringSettings from './TetheringSettings';
import DevelopDefaultsSettings from './DevelopDefaultsSettings';
import { saveDevelopDefaults } from '../../hooks/developDefaultsActions';
import DevelopToolsSide from '../studio/DevelopToolsSide';
import { TextColors, TextVariants, TextWeights } from '../../types/typography';
import { useOsPlatform } from '../../hooks/useOsPlatform';
import { RotateCcw } from 'lucide-react';
import { useUIStore } from '../../store/useUIStore';
import { useSettingsStore, relaunchAfterSettingsSaves } from '../../store/useSettingsStore';
import {
  DEFAULT_PROOF_MARGIN_PERCENT,
  PROOF_MARGIN_PERCENTS,
  VIEWER_BACKGROUNDS,
  resolveViewerBackground
} from '../../utils/viewerDisplay';
import { viewerBackgroundLabel } from './editor/viewerBackgroundMenu';
import { catalogChanged } from '../../utils/catalogWrites';
import { UI_LANGUAGES, systemLanguage as readSystemLanguage } from '../../i18n/systemLanguage';

interface ConfirmModalState {
  confirmText: string;
  confirmVariant: string;
  isOpen: boolean;
  message: string;
  onConfirm(): void;
  title: string;
}

interface DataActionItemProps {
  buttonAction(): void;
  buttonText: string;
  description: React.ReactNode;
  disabled?: boolean;
  icon: React.ReactNode;
  isProcessing: boolean;
  message: string;
  title: string;
}

interface KeybindRowProps {
  def: KeybindDefinition;
  currentCombo?: string[];
  osPlatform: string;
  onSave: (action: string, combo: string[]) => void;
  recordingAction: string | null;
  onStartRecording: (action: string) => void;
  isConflicting: boolean;
  reassignedFrom?: string[];
}

interface SettingsPanelProps {
  appSettings: AppSettings;
  onBack(): void;
  onLibraryRefresh(): void;
  onSettingsChange(settings: AppSettings): Promise<void>;
  rootPaths: string[];
}

interface ProcessingSettings {
  editorPreviewResolution: number;
  smallThumbnailResolution: number;
  mediumThumbnailResolution: number;
  processingBackend: string;
  linuxGpuOptimization: boolean;
  aiGpu: boolean;
  highResZoomMultiplier: number;
  useFullDpiRendering: boolean;
  useWgpuRenderer: boolean;
  thumbnailWorkerThreads: number;
  rawPreprocessingColorNr: number;
  rawPreprocessingSharpening: number;
  applyPreprocessingToNonRaws: boolean;
  useAppleRaw9: boolean;
}

const EXECUTE_TIMEOUT = 3000;

/** Processing settings that take effect after Save & Relaunch. */
const RESTART_PROCESSING_KEYS = [
  'processingBackend',
  'linuxGpuOptimization',
  'aiGpu',
  'useWgpuRenderer',
  'thumbnailWorkerThreads'
] as const satisfies readonly (keyof ProcessingSettings)[];

/** Each interface language in its own name. */
const LANGUAGE_NAMES: Record<string, string> = {
  en: 'English',
  ca: 'Català',
  de: 'Deutsch',
  es: 'Español',
  fr: 'Français',
  it: 'Italiano',
  pl: 'Polski',
  pt: 'Português',
  ru: 'Русский',
  ja: '日本語',
  ko: '한국어',
  'zh-CN': '简体中文',
  'zh-TW': '繁體中文'
};

const resolutions: OptionItem<number>[] = [
  { value: 720, label: '720px' },
  { value: 1280, label: '1280px' },
  { value: 1920, label: '1920px' },
  { value: 2560, label: '2560px' },
  { value: 3840, label: '3840px' }
];

const smallThumbnailResolutions: OptionItem<number>[] = [
  { value: 240, label: '240px' },
  { value: 360, label: '360px' },
  { value: 480, label: '480px' },
  { value: 640, label: '640px' },
  { value: 720, label: '720px' }
];

const mediumThumbnailResolutions: OptionItem<number>[] = [
  { value: 720, label: '720px' },
  { value: 1024, label: '1024px' },
  { value: 1280, label: '1280px' },
  { value: 1440, label: '1440px' },
  { value: 1920, label: '1920px' }
];

const zoomMultiplierOptions: OptionItem<number>[] = [
  { value: 1.0, label: '1.0x (Native)' },
  { value: 0.75, label: '0.75x' },
  { value: 0.5, label: '0.50x (Half)' },
  { value: 0.25, label: '0.25x' }
];

/** Removing a chip from the keyboard keeps the focus in the list: on the next
 * chip, else the previous one, else the field that adds new ones. Chips
 * removed before stay in the page during their exit animation and are
 * skipped (`remaining` holds the values still listed). */
const keepFocusAfterChipRemoval = (chip: HTMLElement, remaining: string[]) => {
  if (!chip.contains(document.activeElement)) return;
  const chips = Array.from(
    chip.parentElement?.querySelectorAll<HTMLElement>(':scope > button[data-chip]') ?? []
  ).filter((other) => other === chip || remaining.includes(other.dataset.chip ?? ''));
  const at = chips.indexOf(chip);
  const target =
    chips[at + 1] ?? chips[at - 1] ?? chip.closest('.pref-control')?.querySelector<HTMLElement>('input[type="text"]');
  target?.focus();
};

const KeybindRow = ({
  def,
  currentCombo,
  osPlatform,
  onSave,
  recordingAction,
  onStartRecording,
  isConflicting,
  reassignedFrom
}: KeybindRowProps) => {
  const { t, i18n } = useTranslation();
  const recording = recordingAction === def.action;

  useEffect(() => {
    if (!recording) return;
    const handler = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        // Escape clears the key being recorded; it does not close Preferences.
        e.preventDefault();
        onSave(def.action, []);
        onStartRecording('');
        return;
      }
      e.preventDefault();
      const parts = normalizeCombo(e, osPlatform);
      // A Slider Key is held down, so only a plain letter can be one (not P, U, X).
      if (isSliderKeyAction(def.action) && !validSliderKeyCombo(parts)) return;
      if (parts.length > 0 && !['ctrl', 'shift', 'alt'].includes(parts[parts.length - 1])) {
        onSave(def.action, parts);
        onStartRecording('');
      }
    };
    window.addEventListener('keydown', handler, { capture: true });
    return () => window.removeEventListener('keydown', handler, { capture: true });
  }, [recording, def.action, onSave, onStartRecording, osPlatform]);

  // An action without a key (none set, or none by default) says so instead of an empty key cap.
  const combo = currentCombo !== undefined ? currentCombo : def.defaultCombo;
  const displayCombo = combo?.length ? combo : null;
  // The button is named by the action and its key ("Undo ⌘ Z"), not by the key alone.
  const id = useId();

  return (
    <div className="flex justify-between items-center py-2">
      <Text variant={TextVariants.label} id={`${id}-action`}>
        {t((def.action === 'show_in_finder' ? revealKey(osPlatform, KEYBIND_REVEAL) : def.description) as ParseKeys)}
      </Text>
      <div className="flex items-center gap-1">
        {!!reassignedFrom?.length && (
          <span role="status" className="text-xs text-yellow-400">
            {t('settings.controls.reassignedFrom', {
              commands: reassignedFrom
                .flatMap((action) => {
                  const definition = KEYBIND_DEFINITIONS.find((d) => d.action === action);
                  return definition
                    ? [
                        t(
                          (action === 'show_in_finder'
                            ? revealKey(osPlatform, KEYBIND_REVEAL)
                            : definition.description) as ParseKeys
                        )
                      ]
                    : [];
                })
                .join(', ')
            })}
          </span>
        )}
        {isConflicting && <span className="text-yellow-400 text-xs">⚠</span>}
        <button
          id={`${id}-key`}
          aria-labelledby={`${id}-action ${id}-key`}
          onClick={() => onStartRecording(def.action)}
          className="flex items-center gap-1 flex-wrap shrink-0"
        >
          {recording ? (
            <Text
              as="kbd"
              variant={TextVariants.small}
              color={TextColors.accent}
              weight={TextWeights.semibold}
              className="px-2 py-1 font-sans bg-bg-primary border border-accent rounded-md animate-pulse"
            >
              {t('settings.controls.pressKey')}
            </Text>
          ) : (
            <Text
              as="kbd"
              variant={TextVariants.small}
              color={TextColors.primary}
              weight={TextWeights.semibold}
              className={`px-2 py-1 font-sans bg-bg-primary border rounded-md cursor-pointer hover:border-accent transition-colors ${isConflicting ? 'border-yellow-400' : 'border-border-color'}`}
            >
              {displayCombo ? (
                comboKeyLabels(displayCombo, osPlatform, i18n.resolvedLanguage).join(' + ')
              ) : (
                <span className="text-text-secondary italic">{t('settings.controls.notAssigned')}</span>
              )}
            </Text>
          )}
        </button>
      </div>
    </div>
  );
};

/** One preference: what it is and does on the left, its control on the right. */
const DataActionItem = ({
  buttonAction,
  buttonText,
  description,
  disabled = false,
  icon,
  isProcessing,
  message,
  title
}: DataActionItemProps) => {
  const { t } = useTranslation();

  return (
    <div className="pref-row">
      <div className="pref-text">
        <div className="pref-label">{title}</div>
        <p className="pref-description">{description}</p>
        {message && <p className="pref-message">{message}</p>}
      </div>
      <div className="pref-control">
        <Button onClick={buttonAction} disabled={isProcessing || disabled}>
          {icon}
          {isProcessing ? t('settings.data.statuses.processing') : buttonText}
        </Button>
      </div>
    </div>
  );
};

export default function SettingsPanel({
  appSettings,
  onBack,
  onLibraryRefresh,
  onSettingsChange,
  rootPaths
}: SettingsPanelProps) {
  const [systemLanguage, setSystemLanguage] = useState('en');
  useEffect(() => {
    let current = true;
    void readSystemLanguage().then((language) => current && setSystemLanguage(language));
    return () => {
      current = false;
    };
  }, []);
  const { t } = useTranslation();
  const [isClearing, setIsClearing] = useState(false);
  const [clearMessage, setClearMessage] = useState('');
  const [isClearingAiTags, setIsClearingAiTags] = useState(false);
  const [aiTagsClearMessage, setAiTagsClearMessage] = useState('');
  const [isClearingTags, setIsClearingTags] = useState(false);
  const [tagsClearMessage, setTagsClearMessage] = useState('');
  const [confirmModalState, setConfirmModalState] = useState<ConfirmModalState>({
    confirmText: t('settings.data.modals.confirmClear'),
    confirmVariant: 'primary',
    isOpen: false,
    message: '',
    onConfirm: () => {},
    title: ''
  });
  const [hasInteractedWithLivePreview, setHasInteractedWithLivePreview] = useState(false);
  const [recordingAction, setRecordingAction] = useState<string | null>(null);

  const [newShortcut, setNewShortcut] = useState('');
  const [newAiTag, setNewAiTag] = useState('');

  const [lensMakers, setLensMakers] = useState<string[]>([]);
  const [lensModels, setLensModels] = useState<string[]>([]);
  const [tempLensMaker, setTempLensMaker] = useState<string>('');
  const [tempLensModel, setTempLensModel] = useState<string>('');

  const [isResettingLayout, setIsResettingLayout] = useState(false);
  const [layoutResetMessage, setLayoutResetMessage] = useState('');

  const osPlatform = useOsPlatform();
  const [processingSettings, setProcessingSettings] = useState<ProcessingSettings>({
    editorPreviewResolution: appSettings?.editorPreviewResolution || 1920,
    smallThumbnailResolution: appSettings?.smallThumbnailResolution || 480,
    mediumThumbnailResolution: appSettings?.mediumThumbnailResolution || 1280,
    processingBackend: appSettings?.processingBackend || 'auto',
    linuxGpuOptimization: appSettings?.linuxGpuOptimization ?? false,
    aiGpu: appSettings?.aiGpu ?? true,
    highResZoomMultiplier: appSettings?.highResZoomMultiplier || 1.0,
    useFullDpiRendering: appSettings?.useFullDpiRendering ?? false,
    useWgpuRenderer: appSettings?.useWgpuRenderer ?? osPlatform !== 'linux',
    thumbnailWorkerThreads: appSettings?.thumbnailWorkerThreads ?? 4,
    rawPreprocessingColorNr: appSettings?.rawPreprocessingColorNr ?? 0.5,
    rawPreprocessingSharpening: appSettings?.rawPreprocessingSharpening ?? 0.35,
    applyPreprocessingToNonRaws: appSettings?.applyPreprocessingToNonRaws ?? false,
    useAppleRaw9: appSettings?.useAppleRaw9 ?? false
  });
  const [restartRequired, setRestartRequired] = useState(false);
  const [relaunchFailed, setRelaunchFailed] = useState(false);
  const [activeCategory, setActiveCategory] = useState('general');
  const contentRef = useRef<HTMLDivElement>(null);
  // A page asked for from outside (the menu bar's About, Keyboard Shortcuts).
  const requestedCategory = useUIStore((state) => state.settingsCategory);
  useEffect(() => {
    if (!requestedCategory) return;
    setActiveCategory(requestedCategory);
    useUIStore.getState().setUI({ settingsCategory: null });
  }, [requestedCategory]);
  const [logPath, setLogPath] = useState<string | null>(null);
  const [logPathLoading, setLogPathLoading] = useState(true);
  const [logPathError, setLogPathError] = useState(false);
  const [dpr, setDpr] = useState(() => (typeof window !== 'undefined' ? window.devicePixelRatio : 1));

  const settingCategories = useMemo(
    () => [
      { id: 'general', label: t('settings.categories.general'), icon: SlidersHorizontal },
      { id: 'interface', label: t('settings.categories.interface'), icon: Palette },
      { id: 'processing', label: t('settings.categories.processing'), icon: Cpu },
      // Its own page (Lightroom keeps previews in Catalog Settings, Capture
      // One in its Image preferences), not the end of a long one.
      // The one place for what unedited photographs start with (G28).
      { id: 'developDefaults', label: t('developDefaults.settings.title'), icon: SlidersVertical },
      { id: 'previews', label: t('previews.settings.title'), icon: Images },
      { id: 'storage', label: t('storage.title'), icon: HardDrive },
      { id: 'tethering', label: t('settings.tethering.title'), icon: Camera },
      { id: 'shortcuts', label: t('settings.categories.shortcuts'), icon: Keyboard },
      { id: 'about', label: t('settings.categories.about'), icon: Info }
    ],
    [t]
  );

  const livePreviewQualityOptions = useMemo<OptionItem<string>[]>(
    () => [
      { value: 'full', label: t('settings.processing.qualities.full') },
      { value: 'high', label: t('settings.processing.qualities.high') },
      { value: 'performance', label: t('settings.processing.qualities.performance') }
    ],
    [t]
  );

  const aiDenoiseQualityOptions = useMemo<OptionItem<string>[]>(
    () => [
      { value: 'auto', label: t('settings.processing.aiDenoiseQualities.auto') },
      { value: 'full', label: t('settings.processing.aiDenoiseQualities.full') },
      { value: 'fast', label: t('settings.processing.aiDenoiseQualities.fast') }
    ],
    [t]
  );
  const filteredBackendOptions = useMemo<OptionItem<string>[]>(() => {
    const rawOptions = [
      { value: 'auto', label: t('settings.processing.backends.auto') },
      { value: 'vulkan', label: t('settings.processing.backends.vulkan') },
      { value: 'dx12', label: t('settings.processing.backends.dx12') },
      { value: 'metal', label: t('settings.processing.backends.metal') },
      { value: 'gl', label: t('settings.processing.backends.gl') }
    ];
    return rawOptions.filter((opt) => {
      if (opt.value === 'metal' && osPlatform !== 'macos') return false;
      if (opt.value === 'dx12' && osPlatform === 'macos') return false;
      // OpenGL is used on Linux only (src-tauri startup.rs GL_BACKEND_USABLE):
      // not built in on macOS, and it crashes at start on Windows (G76).
      if (opt.value === 'gl' && osPlatform !== 'linux') return false;
      return true;
    });
  }, [t, osPlatform]);

  const linearRawOptions = useMemo<OptionItem<string>[]>(
    () => [
      { value: 'auto', label: t('settings.processing.preprocessing.linearOptions.auto') },
      { value: 'gamma', label: t('settings.processing.preprocessing.linearOptions.gamma') },
      { value: 'skip_calib', label: t('settings.processing.preprocessing.linearOptions.skip_calib') },
      { value: 'gamma_skip_calib', label: t('settings.processing.preprocessing.linearOptions.gamma_skip_calib') }
    ],
    [t]
  );

  const tonemapperOptions = useMemo<OptionItem<string>[]>(
    () => [
      { value: 'standard', label: t('settings.processing.preprocessing.tonemapperOptions.standard') },
      { value: 'agx', label: t('settings.processing.preprocessing.tonemapperOptions.agx') },
      { value: 'basic', label: t('settings.processing.preprocessing.tonemapperOptions.basic') }
    ],
    [t]
  );

  useEffect(() => {
    if (typeof window === 'undefined') return;

    const updateDpr = () => setDpr(window.devicePixelRatio);

    const mediaQuery = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
    mediaQuery.addEventListener('change', updateDpr);

    window.addEventListener('resize', updateDpr);

    return () => {
      mediaQuery.removeEventListener('change', updateDpr);
      window.removeEventListener('resize', updateDpr);
    };
  }, []);

  const customAiTags = Array.from(new Set<string>(appSettings?.customAiTags || []));
  const taggingShortcuts = Array.from(new Set<string>(appSettings?.taggingShortcuts || []));

  // Processing choices staged for Save & Relaunch stay staged when another
  // setting is saved meanwhile (the saved settings come back here).
  const stagedProcessing = useRef({ settings: processingSettings, restartRequired });
  stagedProcessing.current = { settings: processingSettings, restartRequired };
  useEffect(() => {
    const saved: ProcessingSettings = {
      editorPreviewResolution: appSettings?.editorPreviewResolution || 1920,
      smallThumbnailResolution: appSettings?.smallThumbnailResolution || 480,
      mediumThumbnailResolution: appSettings?.mediumThumbnailResolution || 1280,
      processingBackend: appSettings?.processingBackend || 'auto',
      linuxGpuOptimization: appSettings?.linuxGpuOptimization ?? false,
      aiGpu: appSettings?.aiGpu ?? true,
      highResZoomMultiplier: appSettings?.highResZoomMultiplier || 1.0,
      useFullDpiRendering: appSettings?.useFullDpiRendering ?? false,
      useWgpuRenderer: appSettings?.useWgpuRenderer ?? true,
      thumbnailWorkerThreads: appSettings?.thumbnailWorkerThreads ?? 4,
      rawPreprocessingColorNr: appSettings?.rawPreprocessingColorNr ?? 0.5,
      rawPreprocessingSharpening: appSettings?.rawPreprocessingSharpening ?? 0.35,
      applyPreprocessingToNonRaws: appSettings?.applyPreprocessingToNonRaws ?? false,
      useAppleRaw9: appSettings?.useAppleRaw9 ?? false
    };
    const staged = stagedProcessing.current;
    const kept = staged.restartRequired
      ? RESTART_PROCESSING_KEYS.filter((key) => staged.settings[key] !== saved[key])
      : [];
    setProcessingSettings({ ...saved, ...Object.fromEntries(kept.map((key) => [key, staged.settings[key]])) });
    setRestartRequired(kept.length > 0);
  }, [appSettings]);

  useEffect(() => {
    const fetchLogPath = async () => {
      try {
        const path: string = await invoke(Invokes.GetLogFilePath);
        setLogPath(path);
      } catch (error) {
        console.error('Failed to get log file path:', error);
        setLogPathError(true);
      } finally {
        setLogPathLoading(false);
      }
    };
    fetchLogPath();
  }, []);

  useEffect(() => {
    invoke<string[]>(Invokes.GetLensfunMakers).then(setLensMakers).catch(console.error);
  }, []);

  const handleProcessingSettingChange = async <K extends keyof ProcessingSettings>(
    key: K,
    value: ProcessingSettings[K]
  ) => {
    setProcessingSettings((prev) => ({ ...prev, [key]: value }));

    if ((RESTART_PROCESSING_KEYS as readonly string[]).includes(key)) {
      setRestartRequired(true);
    } else {
      await onSettingsChange({ ...appSettings, [key]: value });
      if (
        key === 'rawPreprocessingColorNr' ||
        key === 'rawPreprocessingSharpening' ||
        key === 'applyPreprocessingToNonRaws' ||
        key === 'useAppleRaw9'
      ) {
        await invoke(Invokes.ClearImageCaches);
      }
    }
  };

  const handleSaveAndRelaunch = async () => {
    // Queued, not awaited: the relaunch drain below waits for this save within
    // its own bound, so a write that hangs shows the failure message instead
    // of leaving the button spinning for ever.
    void onSettingsChange({
      ...appSettings,
      ...processingSettings
    });
    setRelaunchFailed((await relaunchAfterSettingsSaves(relaunch)).length > 0);
  };

  const handlePreviewModeChange = (mode: 'static' | 'dynamic') => {
    const enableZoomHifi = mode === 'dynamic';
    onSettingsChange({ ...appSettings, enableZoomHifi });
  };

  const handleTempMakerChange = (maker: string) => {
    setTempLensMaker(maker);
    setTempLensModel('');
    setLensModels([]);
    if (maker) {
      invoke<string[]>(Invokes.GetLensfunLensesForMaker, { maker })
        .then((l) => setLensModels(l))
        .catch(console.error);
    }
  };

  const handleAddLens = () => {
    if (tempLensMaker && tempLensModel) {
      const currentLenses: MyLens[] = appSettings?.myLenses || [];
      if (!currentLenses.some((l) => l.maker === tempLensMaker && l.model === tempLensModel)) {
        const newLenses = [...currentLenses, { maker: tempLensMaker, model: tempLensModel }];

        newLenses.sort((a, b) => {
          const makerComp = a.maker.localeCompare(b.maker);
          if (makerComp !== 0) return makerComp;
          return a.model.localeCompare(b.model);
        });

        onSettingsChange({
          ...appSettings,
          myLenses: newLenses
        });
        setTempLensMaker('');
        setTempLensModel('');
        setLensModels([]);
      }
    }
  };

  const handleRemoveLens = (index: number) => {
    const currentLenses: MyLens[] = appSettings?.myLenses || [];
    const newLenses = [...currentLenses];
    newLenses.splice(index, 1);
    onSettingsChange({ ...appSettings, myLenses: newLenses });
  };

  const effectiveRootPaths = rootPaths?.length > 0 ? rootPaths : appSettings?.rootFolders || [];

  const executeClearSidecars = async () => {
    setIsClearing(true);
    setClearMessage(t('settings.data.statuses.deleting'));
    try {
      let totalCount = 0;
      for (const root of effectiveRootPaths) {
        const count: number = await invoke(Invokes.ClearAllSidecars, { rootPath: root });
        totalCount += count;
      }
      setClearMessage(t('settings.data.statuses.sidecarSuccess', { count: totalCount }));
      onLibraryRefresh();
    } catch (err) {
      console.error('Failed to clear sidecars:', err);
      setClearMessage(`Error: ${err}`);
    } finally {
      setTimeout(() => {
        setIsClearing(false);
        setClearMessage('');
      }, EXECUTE_TIMEOUT);
    }
  };

  const executeResetLayout = async () => {
    setIsResettingLayout(true);
    setLayoutResetMessage(t('settings.data.statuses.resettingLayout'));
    try {
      const resetWorkspaceLayout = useUIStore.getState().resetWorkspaceLayout;
      const defaultWorkspace = resetWorkspaceLayout();

      await onSettingsChange({
        ...appSettings,
        workspace: defaultWorkspace
      });

      setLayoutResetMessage(t('settings.data.statuses.layoutResetSuccess'));
    } catch (err) {
      console.error('Failed to reset workspace layout:', err);
      setLayoutResetMessage(`Error: ${err}`);
    } finally {
      setTimeout(() => {
        setIsResettingLayout(false);
        setLayoutResetMessage('');
      }, EXECUTE_TIMEOUT);
    }
  };

  const handleResetLayout = () => {
    setConfirmModalState({
      confirmText: t('settings.data.modals.confirmResetLayout'),
      confirmVariant: 'primary',
      isOpen: true,
      message: t('settings.data.modals.resetLayoutMessage'),
      onConfirm: executeResetLayout,
      title: t('settings.data.modals.confirmResetLayoutTitle')
    });
  };

  const handleClearSidecars = () => {
    setConfirmModalState({
      confirmText: t('settings.data.modals.confirmDeleteAllEdits'),
      confirmVariant: 'destructive',
      isOpen: true,
      message: t('settings.data.modals.sidecarMessage'),
      onConfirm: executeClearSidecars,
      title: t('settings.data.modals.confirmTitle')
    });
  };

  const executeClearAiTags = async () => {
    setIsClearingAiTags(true);
    setAiTagsClearMessage(t('settings.data.statuses.clearingAi'));
    try {
      let totalCount = 0;
      for (const root of effectiveRootPaths) {
        const count: number = await invoke(Invokes.ClearAiTags, { rootPath: root });
        totalCount += count;
      }
      setAiTagsClearMessage(t('settings.data.statuses.aiSuccess', { count: totalCount }));
      onLibraryRefresh();
    } catch (err) {
      console.error('Failed to clear AI tags:', err);
      setAiTagsClearMessage(`Error: ${err}`);
    } finally {
      setTimeout(() => {
        setIsClearingAiTags(false);
        setAiTagsClearMessage('');
      }, EXECUTE_TIMEOUT);
    }
  };

  const handleClearAiTags = () => {
    setConfirmModalState({
      confirmText: t('settings.data.modals.confirmClearAi'),
      confirmVariant: 'destructive',
      isOpen: true,
      message: t('settings.data.modals.aiMessage'),
      onConfirm: executeClearAiTags,
      title: t('settings.data.modals.confirmAiTitle')
    });
  };

  const executeClearTags = async () => {
    setIsClearingTags(true);
    setTagsClearMessage(t('settings.data.statuses.clearingAll'));
    try {
      let totalCount = 0;
      for (const root of effectiveRootPaths) {
        const count: number = await invoke(Invokes.ClearAllTags, { rootPath: root });
        totalCount += count;
      }
      setTagsClearMessage(t('settings.data.statuses.allSuccess', { count: totalCount }));
      // Keyword searches, lists and smart albums follow the cleared tags.
      catalogChanged();
      onLibraryRefresh();
    } catch (err) {
      console.error('Failed to clear tags:', err);
      setTagsClearMessage(`Error: ${err}`);
    } finally {
      setTimeout(() => {
        setIsClearingTags(false);
        setTagsClearMessage('');
      }, EXECUTE_TIMEOUT);
    }
  };

  const handleClearTags = () => {
    setConfirmModalState({
      confirmText: t('settings.data.modals.confirmClearAll'),
      confirmVariant: 'destructive',
      isOpen: true,
      message: t('settings.data.modals.allMessage'),
      onConfirm: executeClearTags,
      title: t('settings.data.modals.confirmAllTitle')
    });
  };

  const shortcutTagVariants = {
    visible: { opacity: 1, scale: 1, transition: { type: 'spring' as const, stiffness: 500, damping: 30 } },
    exit: { opacity: 0, scale: 0.8, transition: { duration: 0.15 } }
  };

  const closeConfirmModal = () => {
    setConfirmModalState({ ...confirmModalState, isOpen: false });
  };

  const handleAddShortcut = () => {
    const parsedTags = newShortcut
      .split(',')
      .map((t) => t.trim().toLowerCase())
      .filter((t) => t.length > 0);

    if (parsedTags.length > 0) {
      const uniqueShortcuts = Array.from(new Set([...taggingShortcuts, ...parsedTags])).sort();
      onSettingsChange({ ...appSettings, taggingShortcuts: uniqueShortcuts });
    }
    setNewShortcut('');
  };

  const handleRemoveShortcut = (shortcutToRemove: string) => {
    const uniqueShortcuts = taggingShortcuts.filter((s) => s !== shortcutToRemove);
    onSettingsChange({ ...appSettings, taggingShortcuts: uniqueShortcuts });
  };

  const handleInputKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      handleAddShortcut();
    }
  };

  const handleAddAiTag = () => {
    const parsedTags = newAiTag
      .split(',')
      .map((t) => t.trim().toLowerCase())
      .filter((t) => t.length > 0);

    if (parsedTags.length > 0) {
      const uniqueTags = Array.from(new Set([...customAiTags, ...parsedTags])).sort();
      onSettingsChange({ ...appSettings, customAiTags: uniqueTags });
    }
    setNewAiTag('');
  };

  const handleRemoveAiTag = (tagToRemove: string) => {
    const uniqueTags = customAiTags.filter((t) => t !== tagToRemove);
    onSettingsChange({ ...appSettings, customAiTags: uniqueTags });
  };

  const handleAiTagInputKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      handleAddAiTag();
    }
  };

  const handleKeybindSave = (action: string, combo: string[]) => {
    void useSettingsStore.getState().assignKeybind(action, combo);
  };

  const reassignedKeys = useSettingsStore((state) => state.keybindReassigned);
  const conflictingKeys = useMemo(() => conflictingActions(appSettings?.keybinds), [appSettings?.keybinds]);

  return (
    <>
      <ConfirmModal {...confirmModalState} onClose={closeConfirmModal} />
      <LayoutGroup id="settings-panel">
        <div className="pref-window">
          {/* A preferences window with its categories at the side (macOS
              System Settings, Capture One/Lightroom preferences). */}
          <nav className="pref-nav" aria-label={t('settings.title')}>
            <div className="pref-nav-title">{t('settings.title')}</div>
            {settingCategories.map((category) => (
              <button
                key={category.id}
                type="button"
                aria-pressed={activeCategory === category.id}
                onClick={() => setActiveCategory(category.id)}
              >
                <category.icon size={15} />
                <span>{category.label}</span>
              </button>
            ))}
            <span className="pref-nav-spacer" />
            <button type="button" className="pref-close" onClick={onBack} data-tooltip={t('settings.tooltips.goHome')}>
              <X size={14} />
              <span>{t('session.dialogs.close')}</span>
            </button>
          </nav>
          <div className="pref-content custom-scrollbar" ref={contentRef}>
            {/* A page opens at its top: the pane keeps its scroll offset across pages, so the
                next tab would open part-way down (or at its end) after a long one (SETSCRQ2).
                Reset when the old page is gone, before the new one fades in. */}
            <AnimatePresence
              mode="wait"
              onExitComplete={() => {
                if (contentRef.current) contentRef.current.scrollTop = 0;
              }}
            >
              {activeCategory === 'interface' && (
                <motion.div key="interface" className="pref-page">
                  <div className="pref-section">
                    <Text as="h2" variant={TextVariants.title} className="pref-section-title">
                      {t('settings.categories.interface')}
                    </Text>
                    <div className="space-y-8">
                      <SettingItem
                        label={t('settings.general.interfaceShade')}
                        description={t('settings.general.interfaceShadeDesc')}
                      >
                        <Dropdown
                          onChange={(value) =>
                            onSettingsChange({ ...appSettings, interfaceShade: interfaceShade(value) })
                          }
                          options={[
                            { value: 'darkest', label: t('settings.general.shadeDarkest') },
                            { value: 'dark-grey', label: t('settings.general.shadeDarkGrey') },
                            { value: 'medium-grey', label: t('settings.general.shadeMediumGrey') }
                          ]}
                          value={interfaceShade(appSettings?.interfaceShade)}
                          triggerClassName="bg-bg-primary"
                        />
                      </SettingItem>
                      <SettingItem
                        label={t('settings.general.uiScale')}
                        description={t('settings.general.uiScaleDesc')}
                      >
                        <Dropdown
                          onChange={(value) => onSettingsChange({ ...appSettings, uiScale: Number(value) })}
                          options={[
                            { value: '1', label: '100 %' },
                            { value: '1.12', label: '112 %' },
                            { value: '1.25', label: '125 %' }
                          ]}
                          value={String(appSettings?.uiScale ?? 1)}
                          triggerClassName="bg-bg-primary"
                        />
                      </SettingItem>

                      <SettingItem
                        label={t('settings.general.developTools')}
                        description={t('settings.general.developToolsDesc')}
                      >
                        <DevelopToolsSide />
                      </SettingItem>

                      <SettingItem
                        label={t('settings.general.viewerBackground')}
                        description={t('settings.general.viewerBackgroundDesc')}
                      >
                        <Dropdown
                          onChange={(value) => onSettingsChange({ ...appSettings, viewerBackground: String(value) })}
                          options={VIEWER_BACKGROUNDS.map((background) => ({
                            value: background,
                            label: viewerBackgroundLabel(background)
                          }))}
                          value={resolveViewerBackground(appSettings)}
                          triggerClassName="bg-bg-primary"
                        />
                      </SettingItem>

                      <SettingItem
                        label={t('settings.general.proofMargin')}
                        description={t('settings.general.proofMarginDesc')}
                      >
                        <Dropdown
                          onChange={(value) =>
                            onSettingsChange({ ...appSettings, viewerProofMarginPercent: Number(value) })
                          }
                          options={PROOF_MARGIN_PERCENTS.map((percent) => ({
                            value: String(percent),
                            label: `${percent} %`
                          }))}
                          value={String(appSettings?.viewerProofMarginPercent ?? DEFAULT_PROOF_MARGIN_PERCENT)}
                          triggerClassName="bg-bg-primary"
                        />
                      </SettingItem>
                    </div>
                  </div>
                </motion.div>
              )}
              {activeCategory === 'general' && (
                <motion.div key="general" className="pref-page">
                  <div className="pref-section">
                    <Text as="h2" variant={TextVariants.title} className="pref-section-title">
                      {t('settings.general.title')}
                    </Text>
                    <div className="space-y-8">
                      <SettingItem label={t('settings.language')} description={t('settings.languageDesc')}>
                        <Dropdown
                          onChange={(value) => onSettingsChange({ ...appSettings, language: value || undefined })}
                          options={[
                            // Not chosen: the system's language (UXR4L-03); saved as no choice.
                            { value: '', label: `${t('settings.languageSystem')} · ${LANGUAGE_NAMES[systemLanguage]}` },
                            ...UI_LANGUAGES.map((value) => ({ value, label: LANGUAGE_NAMES[value] }))
                          ]}
                          value={appSettings?.language || ''}
                          triggerClassName="bg-bg-primary"
                        />
                      </SettingItem>

                      <UpdateSettings appSettings={appSettings} onSettingsChange={onSettingsChange} />
                      <CrashReportSettings appSettings={appSettings} onSettingsChange={onSettingsChange} />
                      <UsageStatsSettings appSettings={appSettings} onSettingsChange={onSettingsChange} />

                      <SettingItem
                        label={t('settings.general.openImportOnCard')}
                        description={t('settings.general.openImportOnCardDesc')}
                      >
                        <Switch
                          checked={appSettings?.openImportOnCard ?? true}
                          id="open-import-on-card-toggle"
                          label={t('settings.general.openImportOnCardSwitch')}
                          onChange={(checked) => onSettingsChange({ ...appSettings, openImportOnCard: checked })}
                        />
                      </SettingItem>

                      <div className="space-y-4">
                        <SettingItem
                          label={t('settings.general.xmpSync')}
                          description={t('settings.general.xmpSyncDesc')}
                        >
                          <Switch
                            checked={appSettings?.enableXmpSync ?? true}
                            id="enable-xmp-sync-toggle"
                            label={t('settings.general.enableXmpSync')}
                            onChange={(checked) => {
                              const newSettings = { ...appSettings, enableXmpSync: checked };
                              if (!checked) {
                                newSettings.createXmpIfMissing = false;
                              }
                              onSettingsChange(newSettings);
                            }}
                          />
                        </SettingItem>

                        <AnimatePresence initial={false}>
                          {(appSettings?.enableXmpSync ?? true) && (
                            <motion.div
                              initial={{ height: 0, opacity: 0 }}
                              animate={{ height: 'auto', opacity: 1 }}
                              exit={{ height: 0, opacity: 0 }}
                              transition={{ duration: 0.3, ease: 'easeInOut' }}
                              className="overflow-hidden"
                            >
                              <div className="pl-4 border-l-2 border-border-color ml-1">
                                <SettingItem
                                  label={t('settings.general.createXmp')}
                                  description={t('settings.general.createXmpDesc')}
                                >
                                  <Switch
                                    checked={appSettings?.createXmpIfMissing ?? false}
                                    id="create-xmp-missing-toggle"
                                    label={t('settings.general.createXmpMissing')}
                                    onChange={(checked) =>
                                      onSettingsChange({ ...appSettings, createXmpIfMissing: checked })
                                    }
                                  />
                                </SettingItem>
                              </div>
                            </motion.div>
                          )}
                        </AnimatePresence>
                      </div>

                      <SettingItem
                        label={t('settings.general.autoAdvance')}
                        description={t('settings.general.autoAdvanceDesc')}
                      >
                        <Switch
                          checked={appSettings?.autoAdvance === true}
                          id="auto-advance-toggle"
                          label={t('settings.general.enableAutoAdvance')}
                          onChange={(checked) => onSettingsChange({ ...appSettings, autoAdvance: checked })}
                        />
                      </SettingItem>

                      <SettingItem
                        label={t('settings.general.builtinPresets')}
                        description={t('settings.general.builtinPresetsDesc')}
                      >
                        <Switch
                          checked={appSettings?.showBuiltinPresets !== false}
                          id="builtin-presets-toggle"
                          label={t('settings.general.showBuiltinPresets')}
                          onChange={(checked) => onSettingsChange({ ...appSettings, showBuiltinPresets: checked })}
                        />
                      </SettingItem>

                      {osPlatform === 'linux' && (
                        <SettingItem
                          label={t('settings.general.nativeTitlebar')}
                          description={t('settings.general.nativeTitlebarDesc')}
                        >
                          <Switch
                            checked={appSettings?.decorations ?? false}
                            id="native-titlebar-toggle"
                            label={t('settings.general.enableOsTitlebar')}
                            onChange={(checked) => {
                              onSettingsChange({ ...appSettings, decorations: checked });
                              getCurrentWindow().setDecorations(checked).catch(console.error);
                            }}
                          />
                        </SettingItem>
                      )}
                    </div>
                  </div>

                  <div className="pref-section">
                    <Text as="h2" variant={TextVariants.title} className="pref-section-title">
                      {t('settings.monitorProfile.section')}
                    </Text>
                    <MonitorProfileSettings />
                  </div>

                  <div className="pref-section">
                    <Text as="h2" variant={TextVariants.title} className="pref-section-title">
                      {t('settings.lenses.title')}
                    </Text>
                    <Text className="mb-6">{t('settings.lenses.description')}</Text>

                    <div className="space-y-8">
                      <div className="bg-bg-primary rounded-lg p-4 border border-border-color">
                        <Text variant={TextVariants.heading} className="mb-3">
                          {t('settings.lenses.addNew')}
                        </Text>
                        <div className="space-y-4">
                          <Dropdown
                            options={lensMakers.map((m) => ({ label: m, value: m }))}
                            value={tempLensMaker}
                            onChange={handleTempMakerChange}
                            placeholder={t('settings.lenses.manufacturerPlaceholder')}
                            aria-label={t('settings.lenses.manufacturerPlaceholder')}
                          />
                          <Dropdown
                            options={lensModels.map((m) => ({ label: m, value: m }))}
                            value={tempLensModel}
                            onChange={setTempLensModel}
                            placeholder={t('settings.lenses.modelPlaceholder')}
                            aria-label={t('settings.lenses.modelPlaceholder')}
                            disabled={!tempLensMaker}
                          />
                          <Button
                            onClick={handleAddLens}
                            disabled={!tempLensMaker || !tempLensModel}
                            className="w-full"
                          >
                            <Plus size={16} className="mr-1" />
                            {t('settings.lenses.addButton')}
                          </Button>
                        </div>
                      </div>

                      <div>
                        <Text variant={TextVariants.heading} className="mb-2">
                          {t('settings.lenses.saved')}
                        </Text>
                        {(!appSettings?.myLenses || appSettings.myLenses.length === 0) && (
                          <Text className="italic">{t('settings.lenses.noLenses')}</Text>
                        )}
                        <div className="divide-y divide-border-color">
                          {(appSettings?.myLenses || []).map((lens: MyLens, index: number) => (
                            <div
                              key={`${lens.maker}-${lens.model}-${index}`}
                              className="flex justify-between items-center py-3 first:pt-0 last:pb-0"
                            >
                              <div className="flex items-center gap-3">
                                <div className="p-2 bg-surface rounded-md text-accent">
                                  <Bookmark size={16} />
                                </div>
                                <div>
                                  <Text color={TextColors.primary} weight={TextWeights.medium}>
                                    {lens.model}
                                  </Text>
                                  <Text variant={TextVariants.small}>{lens.maker}</Text>
                                </div>
                              </div>
                              <button
                                onClick={() => handleRemoveLens(index)}
                                className="p-2 text-text-secondary hover:text-red-400 hover:bg-bg-primary rounded-md transition-colors"
                                data-tooltip={t('settings.lenses.removeTooltip')}
                                aria-label={t('settings.lenses.removeTooltip')}
                              >
                                <Trash2 size={16} />
                              </button>
                            </div>
                          ))}
                        </div>
                      </div>
                    </div>
                  </div>

                  <div className="pref-section">
                    <Text as="h2" variant={TextVariants.title} className="pref-section-title">
                      {t('settings.tagging.title')}
                    </Text>
                    <div className="space-y-8">
                      <div className="space-y-4">
                        <SettingItem
                          description={t('settings.tagging.aiTaggingDesc')}
                          label={t('settings.tagging.aiTagging')}
                        >
                          <Switch
                            checked={appSettings?.enableAiTagging ?? false}
                            id="ai-tagging-toggle"
                            label={t('settings.tagging.automaticAiTagging')}
                            onChange={(checked) => onSettingsChange({ ...appSettings, enableAiTagging: checked })}
                          />
                        </SettingItem>

                        <SettingItem description={t('settings.eyeCheck.desc')} label={t('settings.eyeCheck.title')}>
                          <Switch
                            checked={appSettings?.eyeCheck ?? false}
                            id="eye-check-toggle"
                            label={t('settings.eyeCheck.toggle')}
                            onChange={(checked) => {
                              if (!checked) invoke(Invokes.StopEyeCheck).catch(() => {});
                              onSettingsChange({ ...appSettings, eyeCheck: checked });
                            }}
                          />
                        </SettingItem>

                        <AnimatePresence>
                          {(appSettings?.enableAiTagging ?? false) && (
                            <motion.div
                              initial={{ height: 0, opacity: 0 }}
                              animate={{ height: 'auto', opacity: 1 }}
                              exit={{ height: 0, opacity: 0 }}
                              transition={{ duration: 0.3, ease: 'easeInOut' }}
                              className="overflow-hidden"
                            >
                              <div className="pl-4 border-l-2 border-border-color ml-1 space-y-8">
                                <SettingItem
                                  label={t('settings.tagging.maxAiTags')}
                                  description={t('settings.tagging.maxAiTagsDesc')}
                                >
                                  <Slider
                                    label={t('settings.tagging.amount')}
                                    min={1}
                                    max={20}
                                    step={1}
                                    value={appSettings?.aiTagCount ?? 10}
                                    defaultValue={10}
                                    onChange={(e) =>
                                      onSettingsChange({ ...appSettings, aiTagCount: parseInt(String(e.target.value)) })
                                    }
                                  />
                                </SettingItem>

                                <SettingItem
                                  label={t('settings.tagging.customList')}
                                  description={t('settings.tagging.customListDesc')}
                                >
                                  <div>
                                    <div className="flex flex-wrap gap-2 p-2 bg-bg-primary rounded-md min-h-10 border border-border-color mb-2 items-center">
                                      <AnimatePresence>
                                        {customAiTags.length > 0 ? (
                                          customAiTags.map((tag: string) => (
                                            <motion.button
                                              type="button"
                                              key={tag}
                                              data-chip={tag}
                                              layout
                                              variants={shortcutTagVariants}
                                              initial={false}
                                              animate="visible"
                                              exit="exit"
                                              onClick={(e) => {
                                                keepFocusAfterChipRemoval(
                                                  e.currentTarget,
                                                  customAiTags.filter((other) => other !== tag)
                                                );
                                                handleRemoveAiTag(tag);
                                              }}
                                              data-tooltip={t('settings.tagging.removeCustomTooltip', { tag })}
                                              aria-label={t('settings.tagging.removeCustomTooltip', { tag })}
                                              className="flex items-center gap-1 bg-surface px-2 py-1 rounded-sm group cursor-pointer"
                                            >
                                              <Text variant={TextVariants.label} color={TextColors.primary}>
                                                {tag}
                                              </Text>
                                              <span className="rounded-full group-hover:bg-black/20 p-0.5 transition-colors">
                                                <X size={14} />
                                              </span>
                                            </motion.button>
                                          ))
                                        ) : (
                                          <motion.span
                                            key="no-ai-tags-placeholder"
                                            initial={{ opacity: 0 }}
                                            animate={{ opacity: 1 }}
                                            exit={{ opacity: 0 }}
                                            transition={{ duration: 0.2 }}
                                          >
                                            <Text className="px-1 select-none italic">
                                              {t('settings.tagging.noCustomTags')}
                                            </Text>
                                          </motion.span>
                                        )}
                                      </AnimatePresence>
                                    </div>
                                    <div className="flex items-center gap-2">
                                      <div className="relative flex-1">
                                        <Input
                                          type="text"
                                          value={newAiTag}
                                          onChange={(e) => setNewAiTag(e.target.value)}
                                          onKeyDown={handleAiTagInputKeyDown}
                                          placeholder={t('settings.tagging.addCustomPlaceholder')}
                                          className="pr-10"
                                          bgClassName="bg-bg-primary"
                                        />
                                        <button
                                          onClick={handleAddAiTag}
                                          className="absolute right-1 top-1/2 -translate-y-1/2 p-1.5 rounded-full text-text-secondary hover:text-text-primary hover:bg-surface"
                                          data-tooltip={t('settings.tagging.addCustomTooltip')}
                                          aria-label={t('settings.tagging.addCustomTooltip')}
                                        >
                                          <Plus size={18} />
                                        </button>
                                      </div>
                                      <button
                                        onClick={() => onSettingsChange({ ...appSettings, customAiTags: [] })}
                                        disabled={customAiTags.length === 0}
                                        className="p-2 text-text-secondary hover:text-red-400 hover:bg-surface rounded-md transition-colors disabled:opacity-50 disabled:cursor-not-allowed disabled:hover:text-text-secondary disabled:hover:bg-transparent"
                                        data-tooltip={t('settings.tagging.clearCustomTooltip')}
                                        aria-label={t('settings.tagging.clearCustomTooltip')}
                                      >
                                        <Trash2 size={18} />
                                      </button>
                                    </div>
                                  </div>
                                </SettingItem>
                              </div>
                            </motion.div>
                          )}
                        </AnimatePresence>
                      </div>

                      <SettingItem
                        label={t('settings.tagging.shortcuts')}
                        description={t('settings.tagging.shortcutsDesc')}
                      >
                        <div>
                          <div className="flex flex-wrap gap-2 p-2 bg-bg-primary rounded-md min-h-10 border border-border-color mb-2 items-center">
                            <AnimatePresence>
                              {taggingShortcuts.length > 0 ? (
                                taggingShortcuts.map((shortcut: string) => (
                                  <motion.button
                                    type="button"
                                    key={shortcut}
                                    data-chip={shortcut}
                                    layout
                                    variants={shortcutTagVariants}
                                    initial={false}
                                    animate="visible"
                                    exit="exit"
                                    onClick={(e) => {
                                      keepFocusAfterChipRemoval(
                                        e.currentTarget,
                                        taggingShortcuts.filter((other) => other !== shortcut)
                                      );
                                      handleRemoveShortcut(shortcut);
                                    }}
                                    data-tooltip={t('settings.tagging.removeShortcutTooltip', { shortcut })}
                                    aria-label={t('settings.tagging.removeShortcutTooltip', { shortcut })}
                                    className="flex items-center gap-1 bg-surface px-2 py-1 rounded-sm group cursor-pointer"
                                  >
                                    <Text variant={TextVariants.label} color={TextColors.primary}>
                                      {shortcut}
                                    </Text>
                                    <span className="rounded-full group-hover:bg-black/20 p-0.5 transition-colors">
                                      <X size={14} />
                                    </span>
                                  </motion.button>
                                ))
                              ) : (
                                <motion.span
                                  key="no-shortcuts-placeholder"
                                  initial={{ opacity: 0 }}
                                  animate={{ opacity: 1 }}
                                  exit={{ opacity: 0 }}
                                  transition={{ duration: 0.2 }}
                                  className="text-sm text-text-secondary italic px-1 select-none"
                                >
                                  {t('settings.tagging.noShortcuts')}
                                </motion.span>
                              )}
                            </AnimatePresence>
                          </div>
                          <div className="flex items-center gap-2">
                            <div className="relative flex-1">
                              <Input
                                type="text"
                                value={newShortcut}
                                onChange={(e) => setNewShortcut(e.target.value)}
                                onKeyDown={handleInputKeyDown}
                                placeholder={t('settings.tagging.addShortcutsPlaceholder')}
                                className="pr-10"
                                bgClassName="bg-bg-primary"
                              />
                              <button
                                onClick={handleAddShortcut}
                                className="absolute right-1 top-1/2 -translate-y-1/2 p-1.5 rounded-full text-text-secondary hover:text-text-primary hover:bg-surface"
                                data-tooltip={t('settings.tagging.addShortcutTooltip')}
                                aria-label={t('settings.tagging.addShortcutTooltip')}
                              >
                                <Plus size={18} />
                              </button>
                            </div>
                            <button
                              onClick={() => onSettingsChange({ ...appSettings, taggingShortcuts: [] })}
                              disabled={taggingShortcuts.length === 0}
                              className="p-2 text-text-secondary hover:text-red-400 hover:bg-surface rounded-md transition-colors disabled:opacity-50 disabled:cursor-not-allowed disabled:hover:text-text-secondary disabled:hover:bg-transparent"
                              data-tooltip={t('settings.tagging.clearShortcutsTooltip')}
                              aria-label={t('settings.tagging.clearShortcutsTooltip')}
                            >
                              <Trash2 size={18} />
                            </button>
                          </div>
                        </div>
                      </SettingItem>

                      <div className="pt-8 border-t border-border-color">
                        <div className="space-y-8">
                          <DataActionItem
                            buttonAction={handleClearAiTags}
                            buttonText={t('settings.tagging.clearAiTagsButton')}
                            description={t('settings.tagging.clearAiTagsDesc')}
                            disabled={effectiveRootPaths.length === 0}
                            icon={<Trash2 size={16} className="mr-2" />}
                            isProcessing={isClearingAiTags}
                            message={aiTagsClearMessage}
                            title={t('settings.tagging.clearAiTagsTitle')}
                          />
                          <DataActionItem
                            buttonAction={handleClearTags}
                            buttonText={t('settings.tagging.clearAiTagsButton')}
                            description={t('settings.tagging.clearAllTagsDesc')}
                            disabled={effectiveRootPaths.length === 0}
                            icon={<Trash2 size={16} className="mr-2" />}
                            isProcessing={isClearingTags}
                            message={tagsClearMessage}
                            title={t('settings.tagging.clearAllTagsTitle')}
                          />
                        </div>
                      </div>
                    </div>
                  </div>
                </motion.div>
              )}
              {activeCategory === 'processing' && (
                <motion.div key="processing" className="pref-page">
                  <div className="pref-section">
                    <Text as="h2" variant={TextVariants.title} className="pref-section-title">
                      {t('settings.processing.title')}
                    </Text>
                    <div className="space-y-8">
                      <div>
                        <SettingItem label={t('settings.processing.previewStrategy')}>
                          <PrefSegments
                            label={t('settings.processing.previewStrategy')}
                            options={[
                              { value: 'static', label: t('settings.processing.modes.static') },
                              { value: 'dynamic', label: t('settings.processing.modes.dynamic') }
                            ]}
                            value={appSettings?.enableZoomHifi ? 'dynamic' : 'static'}
                            onChange={handlePreviewModeChange}
                          />
                        </SettingItem>

                        <div className="mt-3">
                          <AnimatePresence mode="wait">
                            {!(appSettings?.enableZoomHifi ?? true) ? (
                              <motion.div
                                key="static-preview"
                                initial={{ opacity: 0, x: 10 }}
                                animate={{ opacity: 1, x: 0 }}
                                exit={{ opacity: 0, x: -10 }}
                                transition={{ duration: 0.2 }}
                              >
                                <Text variant={TextVariants.small} className="mb-4">
                                  {t('settings.processing.staticDesc')}
                                </Text>
                                <div className="pl-4 border-l-2 border-border-color ml-1">
                                  <SettingItem
                                    description={t('settings.processing.previewResDesc')}
                                    label={t('settings.processing.previewRes')}
                                  >
                                    <Dropdown
                                      onChange={(value) =>
                                        handleProcessingSettingChange('editorPreviewResolution', value)
                                      }
                                      options={resolutions}
                                      value={processingSettings.editorPreviewResolution}
                                      triggerClassName="bg-bg-primary"
                                    />
                                  </SettingItem>
                                </div>
                              </motion.div>
                            ) : (
                              <motion.div
                                key="dynamic-preview"
                                initial={{ opacity: 0, x: 10 }}
                                animate={{ opacity: 1, x: 0 }}
                                exit={{ opacity: 0, x: -10 }}
                                transition={{ duration: 0.2 }}
                              >
                                <Text variant={TextVariants.small} className="mb-4">
                                  {t('settings.processing.dynamicDesc')}
                                </Text>
                                <div className="pl-4 border-l-2 border-border-color ml-1 space-y-3">
                                  <SettingItem
                                    description={t('settings.processing.staticPreviewResDesc')}
                                    label={t('settings.processing.staticPreviewRes')}
                                  >
                                    <Dropdown
                                      onChange={(value) =>
                                        handleProcessingSettingChange('editorPreviewResolution', value)
                                      }
                                      options={resolutions}
                                      value={processingSettings.editorPreviewResolution}
                                      triggerClassName="bg-bg-primary"
                                    />
                                  </SettingItem>

                                  <SettingItem
                                    label={t('settings.processing.renderScale')}
                                    description={t('settings.processing.renderScaleDesc')}
                                  >
                                    <Dropdown
                                      onChange={(value) =>
                                        handleProcessingSettingChange('highResZoomMultiplier', value)
                                      }
                                      options={zoomMultiplierOptions}
                                      value={processingSettings.highResZoomMultiplier}
                                      triggerClassName="bg-bg-primary"
                                    />
                                  </SettingItem>

                                  <SettingItem
                                    label={t('settings.processing.highDpi')}
                                    description={
                                      dpr > 1
                                        ? t('settings.processing.highDpiDesc', { dpr })
                                        : t('settings.processing.highDpiDescStandard')
                                    }
                                  >
                                    <Switch
                                      checked={processingSettings.useFullDpiRendering}
                                      disabled={dpr <= 1}
                                      id="full-dpi-rendering-toggle"
                                      label={t('settings.processing.nativeDpi')}
                                      onChange={(checked) =>
                                        handleProcessingSettingChange('useFullDpiRendering', checked)
                                      }
                                    />
                                  </SettingItem>
                                </div>
                              </motion.div>
                            )}
                          </AnimatePresence>
                        </div>
                      </div>

                      <div className="space-y-4">
                        <SettingItem
                          label={t('settings.processing.livePreviews')}
                          description={t('settings.processing.livePreviewsDesc')}
                        >
                          <Switch
                            checked={appSettings?.enableLivePreviews ?? true}
                            id="live-previews-toggle"
                            label={t('settings.processing.enableLivePreviews')}
                            onChange={(checked) => {
                              setHasInteractedWithLivePreview(true);
                              onSettingsChange({ ...appSettings, enableLivePreviews: checked });
                            }}
                          />
                        </SettingItem>

                        <AnimatePresence>
                          {(appSettings?.enableLivePreviews ?? true) && (
                            <motion.div
                              initial={hasInteractedWithLivePreview ? { height: 0, opacity: 0 } : false}
                              animate={{ height: 'auto', opacity: 1 }}
                              exit={{ height: 0, opacity: 0 }}
                              transition={{ duration: 0.3, ease: 'easeInOut' }}
                            >
                              <div className="pl-4 border-l-2 border-border-color ml-1">
                                <SettingItem
                                  label={t('settings.processing.livePreviewQuality')}
                                  description={t('settings.processing.livePreviewQualityDesc')}
                                >
                                  <Dropdown
                                    onChange={(value) =>
                                      onSettingsChange({ ...appSettings, livePreviewQuality: value })
                                    }
                                    options={livePreviewQualityOptions}
                                    value={appSettings?.livePreviewQuality || 'high'}
                                    triggerClassName="bg-bg-primary"
                                  />
                                </SettingItem>
                              </div>
                            </motion.div>
                          )}
                        </AnimatePresence>
                      </div>

                      <SettingItem
                        description={t('settings.processing.smallThumbnailResDesc')}
                        label={t('settings.processing.smallThumbnailRes')}
                      >
                        <Dropdown
                          onChange={(value) => handleProcessingSettingChange('smallThumbnailResolution', value)}
                          options={smallThumbnailResolutions}
                          value={processingSettings.smallThumbnailResolution}
                          triggerClassName="bg-bg-primary"
                        />
                      </SettingItem>

                      <SettingItem
                        description={t('settings.processing.mediumThumbnailResDesc')}
                        label={t('settings.processing.mediumThumbnailRes')}
                      >
                        <Dropdown
                          onChange={(value) => handleProcessingSettingChange('mediumThumbnailResolution', value)}
                          options={mediumThumbnailResolutions}
                          value={processingSettings.mediumThumbnailResolution}
                          triggerClassName="bg-bg-primary"
                        />
                      </SettingItem>

                      <SettingItem
                        label={t('settings.processing.alwaysDecodeRaw')}
                        description={t('settings.processing.alwaysDecodeRawDesc')}
                      >
                        <Switch
                          checked={appSettings?.alwaysDecodeRawThumbnails ?? false}
                          id="always-decode-raw-thumbnails-toggle"
                          label={t('settings.processing.alwaysDecodeRawLabel')}
                          onChange={(checked) => {
                            onSettingsChange({ ...appSettings, alwaysDecodeRawThumbnails: checked });
                          }}
                        />
                      </SettingItem>

                      <SettingItem
                        label={t('settings.processing.workerThreads')}
                        description={t('settings.processing.workerThreadsDesc')}
                      >
                        <Slider
                          label={t('settings.processing.threads')}
                          min={2}
                          max={10}
                          step={1}
                          value={processingSettings.thumbnailWorkerThreads}
                          defaultValue={4}
                          onChange={(e) =>
                            handleProcessingSettingChange('thumbnailWorkerThreads', parseInt(String(e.target.value)))
                          }
                          fillOrigin="min"
                        />
                      </SettingItem>

                      <SettingItem
                        label={t('settings.processing.wgpu')}
                        description={
                          osPlatform === 'linux'
                            ? t('settings.processing.wgpuDescLinux')
                            : t('settings.processing.wgpuDescRecommended')
                        }
                      >
                        <Switch
                          checked={processingSettings.useWgpuRenderer}
                          disabled={osPlatform === 'linux'}
                          id="wgpu-renderer-toggle"
                          label={t('settings.processing.wgpuLabel')}
                          onChange={(checked) => handleProcessingSettingChange('useWgpuRenderer', checked)}
                        />
                      </SettingItem>

                      <SettingItem
                        label={t('settings.processing.backend')}
                        description={t('settings.processing.backendDesc')}
                      >
                        <Dropdown
                          onChange={(value) => handleProcessingSettingChange('processingBackend', value)}
                          options={filteredBackendOptions}
                          value={
                            filteredBackendOptions.some(
                              (option) => option.value === processingSettings.processingBackend
                            )
                              ? processingSettings.processingBackend
                              : 'auto'
                          }
                          triggerClassName="bg-bg-primary"
                        />
                        <GpuBackendState
                          onUseAutomatic={() => handleProcessingSettingChange('processingBackend', 'auto')}
                        />
                      </SettingItem>

                      {osPlatform !== 'macos' && (
                        <SettingItem
                          label={t('settings.processing.aiGpu')}
                          description={t('settings.processing.aiGpuDesc')}
                        >
                          <Switch
                            checked={processingSettings.aiGpu}
                            id="ai-gpu-toggle"
                            label={t('settings.processing.aiGpuLabel')}
                            onChange={(checked) => handleProcessingSettingChange('aiGpu', checked)}
                          />
                        </SettingItem>
                      )}

                      <SettingItem
                        label={t('settings.processing.aiDenoiseQuality')}
                        description={t('settings.processing.aiDenoiseQualityDesc')}
                      >
                        <Dropdown
                          onChange={(value) =>
                            onSettingsChange({
                              ...appSettings,
                              aiDenoiseDefaultQuality: value as 'auto' | 'full' | 'fast'
                            })
                          }
                          options={aiDenoiseQualityOptions}
                          value={appSettings?.aiDenoiseDefaultQuality ?? 'auto'}
                          triggerClassName="bg-bg-primary"
                        />
                      </SettingItem>

                      {osPlatform !== 'macos' && osPlatform !== 'windows' && (
                        <SettingItem
                          label={t('settings.processing.linuxCompat')}
                          description={t('settings.processing.linuxCompatDesc')}
                        >
                          <Switch
                            checked={processingSettings.linuxGpuOptimization}
                            id="gpu-compat-toggle"
                            label={t('settings.processing.linuxCompatLabel')}
                            onChange={(checked) => handleProcessingSettingChange('linuxGpuOptimization', checked)}
                          />
                        </SettingItem>
                      )}

                      {(restartRequired || relaunchFailed) && (
                        <>
                          <Text
                            as="div"
                            color={TextColors.info}
                            className="p-3 bg-blue-900/10 border border-blue-500/50 rounded-lg flex items-center gap-3"
                          >
                            <Info size={18} />
                            <p>{t('settings.processing.restartRequired')}</p>
                          </Text>
                          {relaunchFailed && (
                            <Text as="p" color={TextColors.error} role="alert">
                              {t('settings.processing.saveRelaunchFailed')}
                            </Text>
                          )}
                          <div className="flex justify-end">
                            <Button onClick={handleSaveAndRelaunch}>{t('settings.processing.saveRelaunch')}</Button>
                          </div>
                        </>
                      )}
                    </div>
                  </div>

                  <div className="pref-section">
                    <Text as="h2" variant={TextVariants.title} className="pref-section-title">
                      {t('settings.processing.preprocessing.title')}
                    </Text>
                    <div className="space-y-8">
                      <SettingItem
                        label={t('settings.processing.preprocessing.colorNr')}
                        description={t('settings.processing.preprocessing.colorNrDesc')}
                      >
                        <Slider
                          label={t('settings.tagging.amount')}
                          min={0}
                          max={1.0}
                          step={0.05}
                          value={processingSettings.rawPreprocessingColorNr}
                          defaultValue={0.5}
                          onChange={(e) =>
                            handleProcessingSettingChange('rawPreprocessingColorNr', parseFloat(String(e.target.value)))
                          }
                          fillOrigin="min"
                        />
                      </SettingItem>

                      <SettingItem
                        label={t('settings.processing.preprocessing.sharpening')}
                        description={t('settings.processing.preprocessing.sharpeningDesc')}
                      >
                        <Slider
                          label={t('settings.tagging.amount')}
                          min={0}
                          max={1.0}
                          step={0.05}
                          value={processingSettings.rawPreprocessingSharpening}
                          defaultValue={0.35}
                          onChange={(e) =>
                            handleProcessingSettingChange(
                              'rawPreprocessingSharpening',
                              parseFloat(String(e.target.value))
                            )
                          }
                          fillOrigin="min"
                        />
                      </SettingItem>

                      <SettingItem
                        label={t('settings.processing.preprocessing.applyPreprocessing')}
                        description={t('settings.processing.preprocessing.applyPreprocessingDesc')}
                      >
                        <Switch
                          checked={processingSettings.applyPreprocessingToNonRaws}
                          id="preprocessing-non-raws-toggle"
                          label={t('settings.processing.preprocessing.enablePreprocessingNonRaws')}
                          onChange={(checked) => handleProcessingSettingChange('applyPreprocessingToNonRaws', checked)}
                        />
                      </SettingItem>

                      {osPlatform === 'macos' && (
                        <SettingItem
                          label={t('settings.processing.preprocessing.appleRaw9')}
                          description={t('settings.processing.preprocessing.appleRaw9Desc')}
                        >
                          <Switch
                            checked={processingSettings.useAppleRaw9}
                            id="apple-raw9-toggle"
                            label={t('settings.processing.preprocessing.enableAppleRaw9')}
                            onChange={(checked) => handleProcessingSettingChange('useAppleRaw9', checked)}
                          />
                        </SettingItem>
                      )}

                      <SettingItem
                        label={t('settings.processing.preprocessing.linearRaw')}
                        description={t('settings.processing.preprocessing.linearRawDesc')}
                      >
                        <Dropdown
                          onChange={(value) => onSettingsChange({ ...appSettings, linearRawMode: value })}
                          options={linearRawOptions}
                          value={appSettings?.linearRawMode || 'auto'}
                          triggerClassName="bg-bg-primary"
                        />
                      </SettingItem>

                      <div className="space-y-4">
                        <SettingItem
                          label={t('settings.processing.preprocessing.tonemapperOverride')}
                          description={t('settings.processing.preprocessing.tonemapperOverrideDesc')}
                        >
                          <Switch
                            checked={appSettings?.tonemapperOverrideEnabled ?? false}
                            id="tonemapper-override-toggle"
                            label={t('settings.processing.preprocessing.enableTonemapperOverride')}
                            onChange={(checked) =>
                              onSettingsChange({ ...appSettings, tonemapperOverrideEnabled: checked })
                            }
                          />
                        </SettingItem>

                        <AnimatePresence>
                          {(appSettings?.tonemapperOverrideEnabled ?? false) && (
                            <motion.div
                              initial={{ height: 0, opacity: 0 }}
                              animate={{ height: 'auto', opacity: 1 }}
                              exit={{ height: 0, opacity: 0 }}
                              transition={{ duration: 0.3, ease: 'easeInOut' }}
                            >
                              <div className="pl-4 border-l-2 border-border-color ml-1 space-y-3">
                                <SettingItem
                                  label={t('settings.processing.preprocessing.defaultRawTonemapper')}
                                  description={t('settings.processing.preprocessing.defaultRawTonemapperDesc')}
                                >
                                  <Dropdown
                                    onChange={(value) =>
                                      onSettingsChange({ ...appSettings, defaultRawTonemapper: value })
                                    }
                                    options={tonemapperOptions}
                                    value={appSettings?.defaultRawTonemapper || 'agx'}
                                    triggerClassName="bg-bg-primary"
                                  />
                                </SettingItem>

                                <SettingItem
                                  label={t('settings.processing.preprocessing.defaultNonRawTonemapper')}
                                  description={t('settings.processing.preprocessing.defaultNonRawTonemapperDesc')}
                                >
                                  <Dropdown
                                    onChange={(value) =>
                                      onSettingsChange({ ...appSettings, defaultNonRawTonemapper: value })
                                    }
                                    options={tonemapperOptions}
                                    value={appSettings?.defaultNonRawTonemapper || 'basic'}
                                    triggerClassName="bg-bg-primary"
                                  />
                                </SettingItem>
                              </div>
                            </motion.div>
                          )}
                        </AnimatePresence>
                      </div>
                    </div>
                  </div>

                  <div className="pref-section">
                    <Text as="h2" variant={TextVariants.title} className="pref-section-title">
                      {t('settings.data.title')}
                    </Text>
                    <div className="space-y-8">
                      <DataActionItem
                        buttonAction={handleClearSidecars}
                        buttonText={t('settings.data.clearSidecarsButton')}
                        description={
                          <Text as="span" variant={TextVariants.small}>
                            {t('settings.data.clearSidecarsDesc')}
                            <span className="block font-mono bg-bg-primary p-2 rounded-sm mt-2 break-all border border-border-color whitespace-pre-wrap">
                              {effectiveRootPaths.length > 0
                                ? effectiveRootPaths.join('\n')
                                : t('settings.data.noFolders')}
                            </span>
                          </Text>
                        }
                        disabled={effectiveRootPaths.length === 0}
                        icon={<Trash2 size={16} className="mr-2" />}
                        isProcessing={isClearing}
                        message={clearMessage}
                        title={t('settings.data.clearSidecars')}
                      />

                      <DataActionItem
                        buttonAction={handleResetLayout}
                        buttonText={t('settings.data.resetLayoutButton')}
                        description={t('settings.data.resetLayoutDesc')}
                        icon={<RotateCcw size={16} className="mr-2" />}
                        isProcessing={isResettingLayout}
                        message={layoutResetMessage}
                        title={t('settings.data.resetLayoutTitle')}
                      />

                      <DataActionItem
                        buttonAction={async () => {
                          if (logPath && !logPathLoading && !logPathError) {
                            await invoke(Invokes.ShowInFinder, { path: logPath });
                          }
                        }}
                        buttonText={t('settings.data.logsButton')}
                        description={
                          <Text as="span" variant={TextVariants.small}>
                            {t('settings.data.logsDesc')}
                            <span className="block font-mono bg-bg-primary p-2 rounded-sm mt-2 break-all border border-border-color">
                              {logPathLoading
                                ? t('settings.data.loading')
                                : logPathError
                                  ? t('settings.data.statuses.failedToGetPath')
                                  : logPath}
                            </span>
                          </Text>
                        }
                        disabled={logPathLoading || logPathError || !logPath}
                        icon={<ExternalLinkIcon size={16} className="mr-2" />}
                        isProcessing={false}
                        message=""
                        title={t('settings.data.logs')}
                      />
                    </div>
                  </div>
                </motion.div>
              )}

              {activeCategory === 'storage' && (
                <motion.div key="storage" className="pref-page">
                  <StorageSettings
                    appSettings={appSettings}
                    onSettingsChange={onSettingsChange}
                    onLibraryRefresh={onLibraryRefresh}
                    onOpenPreviews={() => setActiveCategory('previews')}
                  />
                </motion.div>
              )}

              {activeCategory === 'developDefaults' && (
                <motion.div key="developDefaults" className="pref-page">
                  <div className="pref-section">
                    <Text as="h2" variant={TextVariants.title} className="pref-section-title">
                      {t('developDefaults.settings.title')}
                    </Text>
                    <DevelopDefaultsSettings appSettings={appSettings} save={saveDevelopDefaults} />
                  </div>
                </motion.div>
              )}

              {activeCategory === 'tethering' && (
                <motion.div key="tethering" className="pref-page">
                  <div className="pref-section">
                    <Text as="h2" variant={TextVariants.title} className="pref-section-title">
                      {t('settings.tethering.title')}
                    </Text>
                    <TetheringSettings appSettings={appSettings} onSettingsChange={onSettingsChange} />
                  </div>
                </motion.div>
              )}

              {activeCategory === 'previews' && (
                <motion.div key="previews" className="pref-page">
                  <div className="pref-section">
                    <Text as="h2" variant={TextVariants.title} className="pref-section-title">
                      {t('previews.settings.title')}
                    </Text>
                    <div className="space-y-8">
                      <PreviewSettings
                        appSettings={appSettings}
                        onSettingsChange={onSettingsChange}
                        onOpenStorage={() => setActiveCategory('storage')}
                      />
                    </div>
                  </div>
                </motion.div>
              )}

              {activeCategory === 'about' && (
                <motion.div key="about" className="pref-page">
                  <AboutSettings />
                </motion.div>
              )}

              {activeCategory === 'shortcuts' && (
                <motion.div key="shortcuts" className="pref-page">
                  <div className="pref-section">
                    <Text as="h2" variant={TextVariants.title} className="pref-section-title">
                      {t('settings.controls.title')}
                    </Text>
                    <div className="space-y-8">
                      {/* macOS tells a trackpad from a wheel per event
                        (utils/viewerWheel); elsewhere the user says which. */}
                      {osPlatform !== 'macos' && (
                        <SettingItem
                          label={t('settings.controls.optimization')}
                          description={t('settings.controls.optimizationDesc')}
                        >
                          <PrefSegments
                            label={t('settings.controls.optimization')}
                            options={[
                              { value: 'mouse', label: t('settings.controls.modes.mouse') },
                              { value: 'trackpad', label: t('settings.controls.modes.trackpad') }
                            ]}
                            value={(appSettings?.canvasInputMode as 'mouse' | 'trackpad') || 'mouse'}
                            onChange={(value) => onSettingsChange({ ...appSettings, canvasInputMode: value })}
                          />
                        </SettingItem>
                      )}

                      <SettingItem label={t('settings.controls.zoom')} description={t('settings.controls.zoomDesc')}>
                        <Slider
                          label={t('settings.controls.speed')}
                          min={0.1}
                          max={3.0}
                          step={0.1}
                          value={appSettings?.zoomSpeedMultiplier ?? 1.0}
                          defaultValue={1.0}
                          onChange={(e) =>
                            onSettingsChange({
                              ...appSettings,
                              zoomSpeedMultiplier: parseFloat(String(e.target.value))
                            })
                          }
                          fillOrigin="min"
                        />
                      </SettingItem>
                      <SettingItem
                        label={t('settings.controls.zoomClick')}
                        description={t('settings.controls.zoomClickInfo')}
                      >
                        <Switch
                          checked={appSettings?.zoomPhotoToPixelClick ?? false}
                          id="zoom-photo-to-pixel-click"
                          label={t('settings.controls.zoomClickDesc')}
                          onChange={(checked) => {
                            onSettingsChange({ ...appSettings, zoomPhotoToPixelClick: checked });
                          }}
                        />
                      </SettingItem>
                    </div>
                  </div>

                  <div className="pref-section">
                    <Text as="h2" variant={TextVariants.title} className="pref-section-title">
                      {t('settings.controls.keyboardTitle')}
                    </Text>
                    <div className="space-y-8">
                      {' '}
                      {KEYBIND_SECTIONS.map((section) => {
                        const sectionDefs = KEYBIND_DEFINITIONS.filter((d) => d.section === section.id);
                        const userKb = appSettings?.keybinds || {};
                        return (
                          <div key={section.id}>
                            <Text variant={TextVariants.heading}>{t(section.label as ParseKeys)}</Text>
                            <div className="divide-y divide-border-color">
                              {sectionDefs.map((def) => (
                                <KeybindRow
                                  key={def.action}
                                  def={def}
                                  currentCombo={userKb[def.action]}
                                  osPlatform={osPlatform}
                                  onSave={handleKeybindSave}
                                  recordingAction={recordingAction}
                                  onStartRecording={setRecordingAction}
                                  isConflicting={conflictingKeys.has(def.action)}
                                  reassignedFrom={reassignedKeys[def.action]}
                                />
                              ))}
                            </div>
                          </div>
                        );
                      })}
                      <div className="flex justify-end mt-6">
                        <Button variant="ghost" onClick={() => onSettingsChange({ ...appSettings, keybinds: {} })}>
                          {t('settings.controls.resetDefaults')}
                        </Button>
                      </div>
                    </div>
                  </div>
                </motion.div>
              )}
            </AnimatePresence>
          </div>
        </div>
      </LayoutGroup>
    </>
  );
}
