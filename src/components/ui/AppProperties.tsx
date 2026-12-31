import type { ReactNode } from 'react';
import type { LucideIcon } from 'lucide-react';
import { ExportPreset } from './ExportImportProperties';
import { Adjustments, CopyPasteSettings } from '../../utils/adjustments';
import { ToolType } from '../panel/right/Masks';
import type { ModuleLayout, WorkspaceModule } from '../../utils/panelLayout';
import type { FilmstripDock } from '../../utils/filmstripDock';
import type { ImportMetadataPreset } from '../session/IngestMetadata';
import type { MetadataSelection } from '../../utils/librarySearch';
import type { CameraCrops } from '../../utils/cameraCrop';
import type { LastExport } from '../../utils/exportPrevious';
import type { DevelopDefaults, PhotoDefaults } from '../../utils/developDefaults';
import type { InterfaceShade } from '../../utils/themes';

export const GLOBAL_KEYS = [
  ' ',
  'ArrowUp',
  'ArrowDown',
  'ArrowLeft',
  'ArrowRight',
  'f',
  'b',
  'a',
  's',
  'd',
  'r',
  'm',
  'k',
  'p',
  'i',
  'e',
  '0',
  '1',
  '2',
  '3',
  '4',
  '5',
  'Enter'
];
export const OPTION_SEPARATOR = 'separator';
/** A small group caption in a menu (`label`), not selectable. */
export const OPTION_HEADER = 'header';

export enum Invokes {
  StorageUsage = 'storage_usage',
  RestoreThumbnail = 'restore_thumbnail',
  StorageTouchThumbnails = 'storage_touch_thumbnails',
  StorageCancelScan = 'storage_cancel_scan',
  StorageClear = 'storage_clear',
  StorageApplyLimits = 'storage_apply_limits',
  DeleteFilesWithAssociated = 'delete_files_with_associated',
  DeleteFilesFromDisk = 'delete_files_from_disk',
  SharedTrashRefusal = 'shared_trash_refusal',
  AnalyzeNegative = 'analyze_negative',
  AnalyzeNegativeAtPath = 'analyze_negative_at_path',
  SampleFilmBase = 'sample_film_base',
  LibraryRemovePhotos = 'library_remove_photos',
  LibrarySetRemoved = 'library_set_removed',
  ClearImageCaches = 'clear_image_caches',
  CalculateGuidedPerspective = 'calculate_guided_perspective',
  SessionIngestPreview = 'session_ingest_preview',
  SessionIngestCaptureInfo = 'session_ingest_capture_info',
  SessionIngestCaptureTimes = 'session_ingest_capture_times',
  SessionIngestFullPreview = 'session_ingest_full_preview',
  SessionIngestFullRegion = 'session_ingest_full_region',
  SessionIngestFullRegionCancel = 'session_ingest_full_region_cancel',
  SessionIngestFullSize = 'session_ingest_full_size',
  SessionIngestCards = 'session_ingest_cards',
  SessionEjectCard = 'session_eject_card',
  SessionIngestThumbnail = 'session_ingest_thumbnail',
  LibraryCopy = 'library_copy',
  LibraryExportCatalog = 'library_export_catalog',
  LibraryExportCatalogCancel = 'library_export_catalog_cancel',
  LibraryExportCatalogOwned = 'library_export_catalog_owned',
  LibraryImportCatalog = 'library_import_catalog',
  LibraryImportCatalogCancel = 'library_import_catalog_cancel',
  LibraryImportCatalogReview = 'library_import_catalog_review',
  LibraryImportCatalogTravel = 'library_import_catalog_travel',
  SessionCancelIngest = 'session_cancel_ingest',
  SessionLastDirectory = 'session_last_directory',
  SessionLast = 'session_last',
  SessionNamingPreview = 'session_naming_preview',
  SessionFlags = 'session_flags',
  HotFolderSuspend = 'hot_folder_suspend',
  HotFolderResume = 'hot_folder_resume',
  HotFolderStart = 'hot_folder_start',
  HotFolderStop = 'hot_folder_stop',
  LibraryImportPreview = 'library_import_preview',
  LibraryImport = 'library_import',
  LibraryApplySourceGeometry = 'library_apply_source_geometry',
  SessionSummary = 'session_summary',
  SessionPendingXmp = 'session_pending_xmp',
  SessionMissedDuplicates = 'session_missed_duplicates',
  SessionMissedMergedDuplicates = 'session_missed_merged_duplicates',
  SessionWritePendingXmp = 'session_write_pending_xmp',
  SessionSetFlag = 'session_set_flag',
  SessionHasAssets = 'session_has_assets',
  SessionOpen = 'session_open',
  SessionCreate = 'session_create',
  SessionIngestScan = 'session_ingest_scan',
  CatalogAddFolderScan = 'catalog_add_folder_scan',
  SessionIngest = 'session_ingest',
  SessionIngestJobs = 'session_ingest_jobs',
  SessionIngestResume = 'session_ingest_resume',
  SessionIngestForget = 'session_ingest_forget',
  ListLuts = 'list_luts',
  ImportLuts = 'import_luts',
  RemoveLut = 'remove_lut',
  GenerateAiDepthMask = 'generate_ai_depth_mask',
  FrontendReady = 'frontend_ready',
  LaunchPathIsDirectory = 'launch_path_is_directory',
  LaunchPathIsPhoto = 'launch_path_is_photo',
  LaunchPathLibrary = 'launch_path_library',
  CancelThumbnailGeneration = 'cancel_thumbnail_generation',
  LoadAndParseLut = 'load_and_parse_lut',
  ApplyAutoLensCorrectionToPaths = 'apply_auto_lens_correction_to_paths',
  ResolvePastedLens = 'resolve_pasted_lens',
  UpdateThumbnailQueue = 'update_thumbnail_queue',
  BeginImageListing = 'begin_image_listing',
  NextImageListingPage = 'next_image_listing_page',
  CancelImageListing = 'cancel_image_listing',
  CancelModelDownload = 'cancel_model_download',
  AddTagForPaths = 'add_tag_for_paths',
  ApplyAdjustments = 'apply_adjustments',
  ApplyAdjustmentsToPaths = 'apply_adjustments_to_paths',
  QueueSelections = 'queue_selections',
  AdoptSelections = 'adopt_selections',
  ApplyAutoAdjustmentsToPaths = 'apply_auto_adjustments_to_paths',
  AnalyzeSeriesMatch = 'analyze_series_match',
  CancelSeriesMatch = 'cancel_series_match',
  ClearSeriesMatchCache = 'clear_series_match_cache',
  SetRecipeValues = 'set_recipe_values',
  ReplaceRecipes = 'replace_recipes',
  ApplyAiDenoise = 'apply_ai_denoise',
  AiDenoiseDefaultQuality = 'ai_denoise_default_quality',
  AiDenoiseFullMemory = 'ai_denoise_full_memory',
  AiDenoiseFullOnCpu = 'ai_denoise_full_on_cpu',
  RawSensorKind = 'raw_sensor_kind',
  ThirdPartyLicenses = 'third_party_licenses',
  CalculateAutoAdjustments = 'calculate_auto_adjustments',
  CalculateManualTransform = 'calculate_manual_transform',
  ListFontFamilies = 'list_font_families',
  CancelAiTask = 'cancel_ai_task',
  CancelExport = 'cancel_export',
  ClearAllSidecars = 'clear_all_sidecars',
  ClearAiTags = 'clear_ai_tags',
  ClearAllTags = 'clear_all_tags',
  CopyFiles = 'copy_files',
  CreateFolder = 'create_folder',
  CreateVirtualCopy = 'create_virtual_copy',
  DeleteFolder = 'delete_folder',
  DuplicateFile = 'duplicate_file',
  EstimateExportSizes = 'estimate_export_sizes',
  PrepareSuperResolution = 'prepare_super_resolution',
  ExportImages = 'export_images',
  ExportImagesBatch = 'export_images_batch',
  SaveAsTargetStamp = 'save_as_target_stamp',
  PlanExportCollisions = 'plan_export_collisions',
  ExportNamingPreview = 'export_naming_preview',
  ExportProvenancePreview = 'export_provenance_preview',
  ProvenanceIdentity = 'provenance_identity',
  GenerateProvenanceIdentity = 'generate_provenance_identity',
  ImportProvenanceCertificate = 'import_provenance_certificate',
  RemoveProvenanceIdentity = 'remove_provenance_identity',
  ExportQueueJobs = 'export_queue_jobs',
  ExportQueueResume = 'export_queue_resume',
  ExportQueueRemove = 'export_queue_remove',
  ExportQueueItems = 'export_queue_items',
  ExportQueuePause = 'export_queue_pause',
  ExportQueueCancel = 'export_queue_cancel',
  ExportQueueHold = 'export_queue_hold',
  FrontendLog = 'frontend_log',
  GenerateRelightDepth = 'generate_relight_depth',
  LoadRelightPattern = 'load_relight_pattern',
  GenerateAiForegroundMask = 'generate_ai_foreground_mask',
  GenerateAiSkyMask = 'generate_ai_sky_mask',
  GenerateAiPeopleMask = 'generate_ai_people_mask',
  GenerateAiLandscapeMask = 'generate_ai_landscape_mask',
  DetectLandscapeParts = 'detect_landscape_parts',
  DetectPeople = 'detect_people',
  StartContentIndex = 'start_content_index',
  StopContentIndex = 'stop_content_index',
  ContentSearchStatus = 'content_search_status',
  ContentSearchDownload = 'content_search_download',
  CullSuggestions = 'cull_suggestions',
  CullDismiss = 'cull_dismiss',
  ContentSearchRank = 'content_search_rank',
  StartEyeCheck = 'start_eye_check',
  StopEyeCheck = 'stop_eye_check',
  PhotoEyes = 'photo_eyes',
  PhotoEyeSummaries = 'photo_eye_summaries',
  SetFaceEyes = 'set_face_eyes',
  FaceEyeCrops = 'face_eye_crops',
  FaceBoxesShown = 'face_boxes_shown',
  AnalyzeFaceRetouch = 'analyze_face_retouch',
  ApplyFaceRetouchToPaths = 'apply_face_retouch_to_paths',
  GenerateAiSubjectMask = 'generate_ai_subject_mask',
  PrecomputeAiSubjectMask = 'precompute_ai_subject_mask',
  PrefetchLowPeakSubject = 'prefetch_low_peak_subject',
  PrecomputeAiForegroundMask = 'precompute_ai_foreground_mask',
  PrecomputeAiSkyMask = 'precompute_ai_sky_mask',
  PreloadAiMaskModels = 'preload_ai_mask_models',
  AdmitAiAheadWork = 'admit_ai_ahead_work',
  WarmUpAiMaskModels = 'warm_up_ai_mask_models',
  UnloadAiModels = 'unload_ai_models',
  NoteAiMaskUse = 'note_ai_mask_use',
  NoteAiMaskingTools = 'note_ai_masking_tools',
  GeneratePreviewForPath = 'generate_preview_for_path',
  GenerateMaskOverlay = 'generate_mask_overlay',
  SetWindowFullScreen = 'set_window_full_screen',
  SetMaximizeButtonRect = 'set_maximize_button_rect',
  ShowWindowMenu = 'show_window_menu',
  SetWindowMinimum = 'set_window_minimum',
  GenerateMaskThumbnails = 'generate_mask_thumbnails',
  GenerateUncroppedPreview = 'generate_uncropped_preview',
  GetFolderTree = 'get_folder_tree',
  GetFolderChildren = 'get_folder_children',
  GetGpuStartError = 'gpu_start_error',
  GpuBackendStatus = 'gpu_backend_status',
  GpuBackendUseAutomatic = 'gpu_backend_use_automatic',
  GpuFirstDisplayReady = 'gpu_first_display_ready',
  GpuCompiling = 'gpu_compiling',
  GetLogFilePath = 'get_log_file_path',
  GetPinnedFolderTrees = 'get_pinned_folder_trees',
  GetSupportedFileTypes = 'get_supported_file_types',
  HandleExportPresetsToFile = 'handle_export_presets_to_file',
  HandleImportPresetsFromFile = 'handle_import_presets_from_file',
  HandleImportPresetsFromFiles = 'handle_import_presets_from_files',
  HandleImportLegacyPresetsFromFile = 'handle_import_legacy_presets_from_file',
  InvokeGenerativeReplaseWithMaskDef = 'invoke_generative_replace_with_mask_def',
  AutodetectLens = 'autodetect_lens',
  CalculateUpright = 'calculate_upright',
  CalculateAutoStraighten = 'calculate_auto_straighten',
  GetCameraCrops = 'get_camera_crops',
  UndecidedFrameMove = 'undecided_frame_move',
  InstalledSelectionModels = 'installed_selection_models',
  DevelopDefaultsFor = 'develop_defaults_for',
  GetCameraLensProfile = 'get_camera_lens_profile',
  GetLensDistortionParams = 'get_lens_distortion_params',
  GetLensfunLensesForMaker = 'get_lensfun_lenses_for_maker',
  GetLensfunMakers = 'get_lensfun_makers',
  ImportCameraProfile = 'import_camera_profile',
  ListCameraProfiles = 'list_camera_profiles',
  WhiteBalanceInfo = 'white_balance_info',
  WhiteBalanceFromSample = 'white_balance_from_sample',
  AutoGrayMix = 'auto_gray_mix',
  AutoWhiteBalance = 'auto_white_balance_for',
  PlaceLightroomMasks = 'place_lightroom_masks',
  PlaceLightroomRetouch = 'place_lightroom_retouch',
  DetectRedEye = 'detect_red_eye',
  RedEyePoint = 'red_eye_point',
  RedEyesShown = 'red_eyes_shown',
  FindSpotSource = 'find_spot_source',
  WarpDrawnShape = 'warp_drawn_shape',
  FindAnotherSpotSource = 'find_another_spot_source',
  VisualizeSpots = 'visualize_spots',
  FindDust = 'find_dust',
  SyncDustSpots = 'sync_dust_spots',
  LoadImage = 'load_image',
  LoadImageProxy = 'load_image_proxy',
  ActivatePhoto = 'activate_photo',
  PreparePreviewProxies = 'prepare_preview_proxies',
  PrepareEmbeddedStills = 'prepare_embedded_stills',
  PrewarmMaskSource = 'prewarm_mask_source',
  SetMultiView = 'set_multi_view',
  PrepareMultiViewStandIns = 'prepare_multi_view_stand_ins',
  SecondWindowState = 'second_window_state',
  SecondWindowSetOpen = 'second_window_set_open',
  SecondWindowSetLocked = 'second_window_set_locked',
  SecondWindowSetZoom = 'second_window_set_zoom',
  SecondWindowFollow = 'second_window_follow',
  SecondWindowFrames = 'second_window_frames',
  RenderBrowserView = 'render_browser_view',
  ReleaseBrowserCellRegion = 'release_browser_cell_region',
  SetMultiViewZoom = 'set_multi_view_zoom',
  SetMultiViewLive = 'set_multi_view_live',
  BuildPreviews = 'build_previews',
  StopPreviewBuild = 'stop_preview_build',
  PreviewBuildProgress = 'preview_build_progress',
  ProblemReportContext = 'problem_report_context',
  ProblemReportScreenshot = 'problem_report_screenshot',
  DiscardPreviews = 'discard_previews',
  ApplyPreviewLimits = 'apply_preview_limits',
  LoadEmbeddedPreview = 'load_embedded_preview',
  ShowCameraPreview = 'show_camera_preview',
  HideCameraPreview = 'hide_camera_preview',
  LoadMetadata = 'load_metadata',
  KeepDamagedEdits = 'keep_damaged_edits',
  LoadPresets = 'load_presets',
  LoadBuiltinPresets = 'load_builtin_presets',
  CheckUpdates = 'check_updates',
  UpdatesManagedByFlatpak = 'updates_managed_by_flatpak',
  UpdateDownload = 'update_download',
  UpdateCancelDownload = 'update_cancel_download',
  UpdateInstall = 'update_install',
  PrivacyNoticePending = 'privacy_notice_pending',
  PrivacyNoticeAcknowledge = 'privacy_notice_acknowledge',
  ContributionAppInfo = 'contribution_app_info',
  ContributionAvailable = 'contribution_available',
  ContributionDelete = 'contribution_delete',
  ContributionPrepare = 'contribution_prepare',
  ContributionSend = 'contribution_send',
  CrashReportMarkAsked = 'crash_report_mark_asked',
  CrashReportRemove = 'crash_report_remove',
  CrashReportsPending = 'crash_reports_pending',
  CrashReportsSetEnabled = 'crash_reports_set_enabled',
  UsageStatsNoteTools = 'usage_stats_note_tools',
  UsageStatsPreview = 'usage_stats_preview',
  UsageStatsSetEnabled = 'usage_stats_set_enabled',
  MonitorProfileStatus = 'monitor_profile_status',
  MonitorProfileChoose = 'monitor_profile_choose',
  LoadSettings = 'load_settings',
  MoveFiles = 'move_files',
  MoveFolder = 'move_folder',
  PlanMoveFiles = 'plan_move_files',
  PlanMoveFolder = 'plan_move_folder',
  MoveSession = 'move_session',
  SessionFolders = 'session_folders',
  SessionUsableFolder = 'session_usable_folder',
  SessionSetFolder = 'session_set_folder',
  SessionMoveFolderContents = 'session_move_folder_contents',
  ReadExifForPaths = 'read_exif_for_paths',
  CaptureTimePreview = 'capture_time_preview',
  CaptureTimePlan = 'capture_time_plan',
  CaptureTimeApply = 'capture_time_apply',
  StacksList = 'stacks_list',
  StacksGroup = 'stacks_group',
  StacksUnstack = 'stacks_unstack',
  StacksRemove = 'stacks_remove',
  StacksMoveToTop = 'stacks_move_to_top',
  StacksSplit = 'stacks_split',
  StacksMove = 'stacks_move',
  StacksSetCollapsed = 'stacks_set_collapsed',
  StacksRestore = 'stacks_restore',
  StacksAutoPlan = 'stacks_auto_plan',
  StacksAutoApply = 'stacks_auto_apply',
  DuplicatesStart = 'duplicates_start',
  DuplicatesCancel = 'duplicates_cancel',
  DuplicatesGroups = 'duplicates_groups',
  DuplicatesConfirm = 'duplicates_confirm',
  RemoveTagForPaths = 'remove_tag_for_paths',
  PreviewRename = 'preview_rename',
  RenameFiles = 'rename_files',
  RenameKeywordForPaths = 'rename_keyword_for_paths',
  DeleteKeywordForPaths = 'delete_keyword_for_paths',
  RestoreKeywords = 'restore_keywords',
  RenameFolder = 'rename_folder',
  UndoFileOperation = 'undo_file_operation',
  RedoFileOperation = 'redo_file_operation',
  RunningFileOperations = 'running_file_operations',
  StopFileOperation = 'stop_file_operation',
  TrashKeptCopy = 'trash_kept_copy',
  TakeInterruptedOperations = 'take_interrupted_operations',
  SessionTrashContents = 'session_trash_contents',
  EmptySessionTrash = 'empty_session_trash',
  ResetAdjustmentsForPaths = 'reset_adjustments_for_paths',
  SaveMetadataAndUpdateThumbnail = 'save_metadata_and_update_thumbnail',
  SaveCollage = 'save_collage',
  ProofSheetPreview = 'proof_sheet_preview',
  QueueProofSheet = 'queue_proof_sheet',
  SnapshotsList = 'snapshots_list',
  SnapshotCreate = 'snapshot_create',
  SnapshotRename = 'snapshot_rename',
  SnapshotUpdate = 'snapshot_update',
  SnapshotDelete = 'snapshot_delete',
  SnapshotThumbnail = 'snapshot_thumbnail',
  ProfileThumbnails = 'profile_thumbnails',
  CancelProfileThumbnails = 'cancel_profile_thumbnails',
  PresetThumbnails = 'preset_thumbnails',
  CancelPresetThumbnails = 'cancel_preset_thumbnails',
  SessionAlbumAdd = 'session_album_add',
  SessionAllTextMetadata = 'session_all_text_metadata',
  SessionAlbumPaths = 'session_album_paths',
  SessionAlbumRemove = 'session_album_remove',
  SessionAlbums = 'session_albums',
  SessionCreateAlbum = 'session_create_album',
  SessionDeleteAlbum = 'session_delete_album',
  SessionMoveAlbum = 'session_move_album',
  SessionOffline = 'session_offline',
  SessionXmpCheck = 'session_xmp_check',
  SessionXmpReview = 'session_xmp_review',
  SessionXmpResolve = 'session_xmp_resolve',
  SessionXmpUndo = 'session_xmp_undo',
  SessionRelink = 'session_relink',
  SessionRelinkFolder = 'session_relink_folder',
  SessionPreviousImport = 'session_previous_import',
  FolderSyncScan = 'folder_sync_scan',
  FolderSyncCancel = 'folder_sync_cancel',
  FolderSyncApply = 'folder_sync_apply',
  CatalogFolders = 'catalog_folders',
  SessionRenameAlbum = 'session_rename_album',
  SessionSearch = 'session_search',
  SessionPathsAsListed = 'session_paths_as_listed',
  SessionFacets = 'session_facets',
  SessionKeywordCopies = 'session_keyword_copies',
  SessionKeywordsDeclared = 'session_keywords_declared',
  SessionKeywordDeclare = 'session_keyword_declare',
  SessionKeywordsDeclaredApply = 'session_keywords_declared_apply',
  SessionKeywordsDeclaredRename = 'session_keywords_declared_rename',
  SessionKeywordsDeclaredDelete = 'session_keywords_declared_delete',
  SessionCreateSmartAlbum = 'session_create_smart_album',
  SessionSetSmartAlbumRules = 'session_set_smart_album_rules',
  SessionSetTextMetadata = 'session_set_text_metadata',
  SavePresets = 'save_presets',
  LibraryFlush = 'library_flush',
  LibraryChange = 'library_change',
  SaveSettings = 'save_settings',
  SampleLumaRange = 'sample_luma_range',
  SamplePreviewColor = 'sample_preview_color',
  SamplePreviewPatch = 'sample_preview_patch',
  FollowScopeReferenceMoves = 'follow_scope_reference_moves',
  SampleScopePoints = 'sample_scope_points',
  SampleScopeReferencePoint = 'sample_scope_reference_point',
  SetScopeReference = 'set_scope_reference',
  SetScopeView = 'set_scope_view',
  SampleCurveInput = 'sample_curve_input',
  SampleLevelsInput = 'sample_levels_input',
  SampleMixerInput = 'sample_mixer_input',
  SampleColorRangeInput = 'sample_color_range_input',
  SampleColorRangeResult = 'sample_color_range_result',
  LevelsInputHistogram = 'levels_input_histogram',
  SamplePreviewWhiteBalance = 'sample_preview_white_balance',
  SamplePreviewGreyWorld = 'sample_preview_grey_world',
  SetColorLabelForPaths = 'set_color_label_for_paths',
  SetRatingForPaths = 'set_rating_for_paths',
  RestoreCulling = 'restore_culling',
  ShowInFinder = 'show_in_finder',
  SetAppMenu = 'set_app_menu',
  SetAppMenuState = 'set_app_menu_state',
  AppMenuTextAction = 'app_menu_text_action',
  KeyboardLayout = 'keyboard_layout',
  OpenWithDescribe = 'open_with_describe',
  OpenWithPick = 'open_with_pick',
  OpenWithApps = 'open_with_apps',
  OpenWithOpen = 'open_with_open',
  OpenWithPrefs = 'open_with_prefs',
  EditWithApps = 'edit_with_apps',
  EditWithSetRecipe = 'edit_with_set_recipe',
  EditWithSetProgramSettings = 'edit_with_set_program_settings',
  EditWithStart = 'edit_with_start',
  EditWithFinish = 'edit_with_finish',
  EditWithInterrupted = 'edit_with_interrupted',
  InterruptedBatches = 'interrupted_batches',
  DismissInterruptedBatch = 'dismiss_interrupted_batch',
  StartBackgroundIndexing = 'start_background_indexing',
  MergePhotos = 'merge_photos',
  SaveMerge = 'save_merge',
  RefinishMerge = 'refinish_merge',
  DiscardMerge = 'discard_merge',
  QuitSaving = 'quit_saving',
  FinishQuit = 'finish_quit',
  CancelQuit = 'cancel_quit',
  UpdateWgpuTransform = 'update_wgpu_transform',
  RenderSplitBefore = 'render_split_before',
  UpdateExifFields = 'update_exif_fields',
  FileSize = 'file_size',
  GetAlbums = 'get_albums',
  AddToAlbum = 'add_to_album',
  GetAlbumImages = 'get_album_images',
  TetherAutofocus = 'tether_autofocus',
  TetherCameras = 'tether_cameras',
  TetherCapture = 'tether_capture',
  TetherConnect = 'tether_connect',
  TetherDisconnect = 'tether_disconnect',
  TetherLiveView = 'tether_live_view',
  TetherLiveViewFrame = 'tether_live_view_frame',
  TetherNextCapture = 'tether_next_capture',
  TetherSetSetting = 'tether_set_setting',
  TetherSettings = 'tether_settings',
  TetherStatus = 'tether_status'
}

export enum ExifOverlay {
  Off = 'off',
  Hover = 'hover',
  Always = 'always'
}

export enum Panel {
  Adjustments = 'adjustments',
  Crop = 'crop',
  Export = 'export',
  Masks = 'masks',
  Metadata = 'metadata',
  Presets = 'presets',
  FolderTree = 'folderTree'
}

export type PanelRegion = 'leftTop' | 'leftBottom' | 'rightTop' | 'rightBottom';

export enum RawStatus {
  All = 'all',
  NonRawOnly = 'nonRawOnly',
  RawOnly = 'rawOnly'
}

export enum SortDirection {
  Ascending = 'asc',
  Descending = 'desc'
}

type FolderSortKey = 'name' | 'modified' | 'created' | 'imageCount';

export interface FolderTreeSort {
  key: FolderSortKey;
  order: SortDirection;
}

export enum ThumbnailAspectRatio {
  Cover = 'cover',
  Contain = 'contain',
  Justified = 'justified'
}

export interface WorkspaceState {
  leftPanelWidth: number;
  rightPanelWidth: number;
  leftTopHeight: number;
  rightTopHeight: number;
  panelLayout: Record<PanelRegion, Panel[]>;
  activePanels: Record<PanelRegion, Panel | null>;
  panelSwitcherPlacement: Record<PanelRegion, 'left' | 'right' | 'top' | 'bottom'>;
}

export interface CustomAspectRatio {
  width: number;
  height: number;
}

export type GroupPreference = 'jpeg' | 'raw';
export type GroupingMode = 'off' | GroupPreference;

/** Capture One-style mask visibility in the editor viewer. */
export type MaskDisplay = 'always' | 'drawing' | 'grayscale' | 'never';

/** Library location restored at startup (`LastFolderState` in app_settings.rs). */
export interface LastFolderState {
  currentFolderPath: string | null;
  expandedFolders: string[];
  activeAlbumId: string | null;
  expandedAlbumGroups: string[];
  /** The library the view belongs to; a view is only restored in it. */
  sessionDirectory?: string | null;
}

/** A lens saved in the settings for manual lens correction (`MyLens` in app_settings.rs). */
export interface MyLens {
  maker: string;
  model: string;
}

/** What `activate_photo` put on screen natively for the next photograph. */
export type Activation = 'none' | 'developed' | 'still';

/** Crop grid: always, only while the frame is dragged (Capture One), or off. */
export type CropGrid = 'always' | 'drag' | 'off';

export interface AppSettings {
  ingestDialogSize?: { width: number; height: number; maximized: boolean };
  exportDialogSize?: { width: number; height: number; maximized: boolean };
  checkForUpdates?: boolean;
  /** Backend-owned Unix timestamp in seconds throttling automatic update checks. */
  lastUpdateCheck?: number | null;
  /** Backend-owned: the first-start privacy notice was shown (Windows copies without an installer page). */
  privacyNoticeSeen?: boolean | null;
  /** Rawtonic's own presets and styles in the Styles panel and the tools' preset menus (missing: shown). */
  showBuiltinPresets?: boolean;
  favoriteProfiles?: string[];
  /** Develop: a rating or flag key steps to the next photograph (missing: off). */
  autoAdvance?: boolean;
  /** Offer a crash report after Rawtonic quit unexpectedly (missing: yes). */
  crashReports?: boolean;
  /** Anonymous weekly usage statistics (ADR 0017); off unless true. */
  usageStats?: boolean;
  /** ICC profile chosen for the preview instead of the monitor's (Windows); the app saves it itself (`monitor_profile_choose`). */
  monitorProfile?: string | null;
  /** Connect Canon cameras on the camera library's untested path to help
   * test it (Preferences > Tethering); off unless true. */
  tetherExperimentalCanon?: boolean;
  /** Open Import when a memory card is inserted (missing: on). */
  openImportOnCard?: boolean;
  updatePrereleases?: boolean;
  dismissedUpdateVersion?: string;
  /** The version that ran last; a newer one shows its CHANGELOG section once. */
  lastRunVersion?: string;
  /** Show "What's new" after an update (missing: yes). */
  showWhatsNew?: boolean;
  decorations?: boolean;
  editorPreviewResolution?: number;
  smallThumbnailResolution?: number;
  mediumThumbnailResolution?: number;
  enableZoomHifi?: boolean;
  useFullDpiRendering?: boolean;
  highResZoomMultiplier?: number;
  enableLivePreviews?: boolean;
  livePreviewQuality?: string;
  maskDisplay?: MaskDisplay;
  maskDisplayRestore?: MaskDisplay;
  maskColor?: string;
  /** Size of the interface's panels and bars (1, 1.12 or 1.25). */
  uiScale?: number;
  /** Brightness of the interface chrome, independent of Viewer background. */
  interfaceShade?: InterfaceShade;
  maskOpacity?: number;
  radialDrawInside?: boolean;
  cropGrid?: CropGrid;
  cropShade?: number;
  /** Open tools ("<column>/<tool>") and the tool order per column. */
  toolLayout?: ToolLayout;
  /** Ids of the favourite presets and styles, in the order starred. */
  favoritePresets?: string[];
  /** The presets panel as a list (missing) or a grid of the open photo with each preset. */
  presetLayout?: 'list' | 'grid';
  /** Preferences → Develop defaults (src/utils/developDefaults.ts). */
  developDefaults?: DevelopDefaults;
  /** The brush's last size, hardness, opacity and flow. */
  brushDefaults?: Partial<Pick<BrushSettings, 'size' | 'hardness' | 'opacity' | 'flow'>>;
  enableAiTagging?: boolean;
  /** Maximum concurrent tagging tasks (missing: 3; at least 1 when used). */
  taggingThreadCount?: number | null;
  /** Read every face's eyes in the background for culling (turned on by
   * the first Check Eyes; `face_eyes`). */
  eyeCheck?: boolean;
  /** Index what the open library's photographs show for the search box's
   * Content mode (turned on by the search model's download;
   * `content_search`). */
  contentSearch?: boolean;
  aiTagCount?: number;
  customAiTags?: string[];
  filterCriteria?: FilterCriteria;
  lastFolderState?: LastFolderState | null;
  pinnedFolders?: string[];
  lastRootPath: string | null;
  rootFolders?: string[];
  recentLibraries?: string[];
  libraryViewMode?: LibraryViewMode;
  /** Per folder: whether its grid includes the photos of its subfolders. */
  subfolderViews?: Record<string, boolean>;
  sortCriteria?: SortCriteria;
  /** Legacy theme picker value; kept but ignored. interfaceShade controls the chrome. */
  theme?: string;
  thumbnailSize?: ThumbnailSize;
  gridThumbnailSize?: number;
  thumbnailAspectRatio?: ThumbnailAspectRatio;
  uiVisibility?: UiVisibility;
  processingBackend?: string;
  aiGpu?: boolean;
  /** The AI Denoise quality photos get when AI Denoise is first turned on:
   * 'full', 'fast' or 'auto' / missing for this computer's
   * (`ai_denoise::default_quality`). */
  aiDenoiseDefaultQuality?: 'auto' | AiDenoiseQuality;
  linuxGpuOptimization?: boolean;
  /** Records the one-time migration disabling the old Linux GPU optimization default. */
  linuxGpuOptimizationMigratedV1?: boolean | null;
  exportPresets?: ExportPreset[];
  /** Export with Previous: the last export queued per library (utils/exportPrevious). */
  lastExports?: Record<string, LastExport>;
  importMetadataPresets?: ImportMetadataPreset[];
  myLenses?: MyLens[];
  customAspectRatios?: CustomAspectRatio[];
  adjustmentLayout?: AdjustmentLayout;
  enableFolderImageCounts?: boolean;
  displayEditIcon?: boolean;
  linearRawMode?: string;
  thumbnailWorkerThreads?: number;
  imageCacheSize?: number;
  thumbnailCacheLimitGb?: number;
  aiCacheLimitGb?: number;
  rawPreprocessingColorNr?: number;
  rawPreprocessingSharpening?: number;
  applyPreprocessingToNonRaws?: boolean;
  useAppleRaw9?: boolean;
  enableXmpSync?: boolean;
  createXmpIfMissing?: boolean;
  isWaveformVisible?: boolean;
  waveformHeight?: number;
  activeWaveformChannel?: string;
  /** The vectorscope's zoom (1 or 2); unset: 1. */
  vectorscopeZoom?: number;
  /** The vectorscope shows the skin range around its skin line; unset: off. */
  vectorscopeSkinRange?: boolean;
  useWgpuRenderer?: boolean;
  /** Replaced by viewerBackground (true → 'medium'); still read from old settings. */
  editorNeutralGreyBg?: boolean;
  /** Develop viewer background around the photograph (utils/viewerDisplay). */
  viewerBackground?: string;
  /** Develop viewer: fit leaves a proof margin around the photograph (Alt+X). */
  viewerProofMargin?: boolean;
  /** The zoom level Z goes to from fit (utils/viewerDisplay ZOOM_LEVELS); None: 100 %. */
  viewerZoomLevel?: number;
  /** Proof margin size in % of the viewer's shorter side. */
  viewerProofMarginPercent?: number;
  /** Develop viewer bar: R, G, B under the pointer (View menu). */
  pointerReadout?: boolean;
  /** Show the white balance picker's loupe. Defaults to true. */
  showWbLoupe?: boolean;
  /** The pointer readout's and picker loupe's unit; unset: 0–255. */
  pointerReadoutUnit?: 'rgb255' | 'percent';
  /** The sample points' readout format: rgb, lab or hsl; unset: rgb. */
  samplePointFormat?: string;
  canvasInputMode?: 'mouse' | 'trackpad';
  zoomSpeedMultiplier?: number;
  keybinds?: { [action: string]: string[] };
  tonemapperOverrideEnabled?: boolean;
  defaultRawTonemapper?: string;
  defaultNonRawTonemapper?: string;
  copyPasteSettings?: CopyPasteSettings;
  enableFocusMode?: boolean;
  enableToolFocusMode?: boolean;
  openTreeSections?: string[];
  folderIcons?: Record<string, string>;
  exifOverlay?: ExifOverlay;
  language?: string;
  fontFamily?: string;
  folderTreeSort?: FolderTreeSort;
  taggingShortcuts?: string[];
  libraryDisplayMode?: LibraryDisplayMode;
  grouping?: GroupingMode;
  requireMatchingExif?: boolean;
  groupEditedFiles?: boolean;
  /** Legacy setting accepted on read; Rust deliberately omits it when saving. */
  groupAssociatedFiles?: boolean | null;
  groupPreferredType?: GroupPreference; // legacy
  alwaysDecodeRawThumbnails?: boolean;
  /** Long edge of Standard previews at least (px); unset or 0: sized to the Develop view. */
  standardPreviewSize?: number;
  /** Days after their last use when 1:1 previews are discarded; unset: 30, 0: never. */
  discardFullPreviewsDays?: number;
  /** Most the Standard previews of one previews folder may take (GB); unset: 10, 0: no limit. */
  standardPreviewsLimitGb?: number;
  workspace?: WorkspaceState;
}

export interface BrushSettings {
  feather: number;
  /** Capture One's brush opacity and flow in percent (default 100). */
  flow?: number;
  /** Capture One's brush hardness in percent; replaces feather when set. */
  hardness?: number;
  opacity?: number;
  size: number;
  tool: ToolType;
  /** Lightroom's and Capture One's Auto Mask: strokes keep to colours like
   * the one under the brush centre. */
  autoMask?: boolean;
  /** Pen pressure scales new pen strokes' size and/or flow (absent: size on,
   * flow off, as Capture One's Pen Pressure). A mouse paints at full
   * pressure (user decision D3). */
  pressureSize?: boolean;
  pressureFlow?: boolean;
}

export enum LibraryViewMode {
  Flat = 'flat',
  Recursive = 'recursive'
}

export const EditedStatus = {
  All: 'all',
  EditedOnly: 'editedOnly',
  UneditedOnly: 'uneditedOnly'
} as const;

export type EditedStatus = (typeof EditedStatus)[keyof typeof EditedStatus];

/** A culling suggestion (`rawtonic_catalog::cull::CRITERIA`). */
export type CullCriterion = 'misfire' | 'document' | 'eyesClosed';

export interface FilterCriteria {
  colors: Array<string>;
  rating: number;
  rawStatus: RawStatus;
  editedStatus?: EditedStatus;
  flag?: 'all' | 'picked' | 'unflagged' | 'rejected';
  /** Faces' eyes: closed (or partly, never counting uncertain ones) or
   * needing a check (`face_eyes`). */
  eyes?: 'all' | 'closed' | 'check';
  /** A culling suggestion the photographer has not dismissed
   * (`rawtonic_catalog::cull`): the Culling panel's filters. */
  suggestion?: 'all' | CullCriterion;
  /** Values chosen in the Library's metadata lists (camera, lens, …); the
   * library's catalog finds the photographs that have them. */
  metadata?: MetadataSelection;
}

export interface Folder {
  /** Created by a tool preset menu; hide while empty. Explicit user folders stay. */
  automatic?: boolean;
  children: Preset[];
  id?: string | undefined;
  name?: string | undefined;
  imageCount?: number;
}

export interface ImageFile {
  is_edited: boolean;
  modified: number;
  path: string;
  rating: number;
  tags: Array<string> | null;
  exif: { [key: string]: string } | null;
  is_virtual_copy: boolean;
  is_cloud_placeholder: boolean;
  is_raw: boolean;
  content_type?: string | null;
  group_id: string | null;
  /** The file is missing or on a disconnected drive; the library still holds
   * the photograph (it opens on its previews). */
  is_offline?: boolean;
  /** The disconnected drive the file is on. */
  offline_volume?: string | null;
}

/** A photograph whose file is offline, as the session lists it. */
export interface OfflineEntry {
  path: string;
  volume: string | null;
  mtime: number;
  /** Its folder is gone too (renamed, moved, or its drive disconnected). */
  folder_missing: boolean;
  /** Its virtual copies the library keeps (copy ids), offline with it. */
  copies?: string[];
}

/** What a relink found and did (`session_relink`, `session_relink_folder`). */
export interface RelinkReport {
  relinked: Array<[string, string]>;
  mismatched: string[];
  taken: string[];
  not_found: number;
}

/** Props the context menu passes to an option's `customComponent`, next to the option's `customProps`. */
export interface ContextMenuCustomProps {
  hideContextMenu(): void;
}

export interface ToolLayout {
  open?: Record<string, boolean>;
  order?: Record<string, string[]>;
  sliderOrder?: Record<string, string[]>;
  /** Columns that keep one tool open at a time (opening one closes the others). */
  solo?: Record<string, boolean>;
}

export interface Option {
  color?: string;
  /**
   * Replaces a submenu's rows when it is that submenu's only entry, rendered as
   * `<customComponent {...customProps} hideContextMenu={…} />`. A method signature,
   * so components taking no props or extending ContextMenuCustomProps both fit.
   */
  customComponent?(props: ContextMenuCustomProps): ReactNode;
  customProps?: object;
  /** A choice in a group: shows a check mark when true, room for one when false. */
  checked?: boolean;
  /** An independent on/off command (menuitemcheckbox) rather than one choice of a group (menuitemradio). */
  toggle?: boolean;
  disabled?: boolean;
  icon?: LucideIcon;
  isDestructive?: boolean;
  label?: string;
  wrapLabel?: boolean;
  onClick?(): void;
  onRightClick?(): void;
  /** The command's key, shown at the row's right ("Ctrl+Shift+E", "P"). */
  shortcut?: string | null;
  /** The row's tooltip, also while it is disabled (why it is). */
  title?: string;
  submenu?: Option[];
  type?: string;
}

export enum Orientation {
  Horizontal = 'horizontal',
  Vertical = 'vertical'
}

export interface Preset {
  adjustments: Partial<Adjustments>;
  folder?: Folder;
  id: string;
  name: string;
  includeMasks?: boolean;
  includeCropTransform?: boolean;
  /** "tool": one tool's settings; "style": a whole look (default);
   * "adaptive": a built-in of AI layers only, applied as a preset (its
   * Amount scales its layers' settings; nothing to take back as a style). */
  presetType?: 'tool' | 'style' | 'adaptive';
  /** A preset of one tool's menu: that tool's parameters, which "Update
   * with current settings" keeps to. */
  toolKeys?: string[];
  /** One of Rawtonic's own, read-only presets (`load_builtin_presets`). */
  builtin?: boolean;
  /** A built-in's revision; recipes keep the values it had when applied. */
  version?: number;
}

export interface Progress {
  stage?: string;
  completed?: number;
  current?: number;
  total: number;
}

/** Sidecar metadata from `load_metadata` / `load_image` (`ImageMetadata` in image_processing.rs). */
export interface ImageMetadata {
  recipeRevision?: string;
  version: number;
  rating: number;
  /** The stored recipe as saved; `null` when the image has never been edited. */
  adjustments: Adjustments | null;
  tags: string[] | null;
  exif?: { [key: string]: string };
}

/** Result of `load_image` (`LoadImageResult` in image_loader.rs). */
/** AI Denoise's quality (`aiDenoiseQuality`): 'full' runs MatchFilter,
 * 'fast' the smaller network distilled from it. */
export type AiDenoiseQuality = 'full' | 'fast';

export interface LoadImageResult {
  width: number;
  height: number;
  metadata: ImageMetadata;
  exif: { [key: string]: string };
  is_raw: boolean;
  /** AI Denoise amount the source was developed with (0 … 100). */
  ai_denoise: number;
  /** Its `aiDenoiseVersion` (1 when off). */
  ai_denoise_version: number;
  /** Its `aiDenoiseQuality` as it rendered ('full' when off). */
  ai_denoise_quality?: AiDenoiseQuality;
  /** Why the recipe's AI Denoise could not be applied. */
  ai_denoise_error?: string | null;
  /** The source is that skipped sensor's rawler decode (`aiDenoiseStandIn`). */
  ai_denoise_stand_in?: boolean;
  /** The RAW is offline; the photograph opened on its 1:1 or Standard preview. */
  offline?: OfflinePreview | null;
  /** The source was developed for the multi-scale colour noise filter (no
   * decode-time chroma clean-up); null for preview data. */
  color_noise_multiscale?: boolean | null;
  /** The source was developed with the second dead-photosite test
   * (`renderVersion` 3); null for preview data. */
  dead_pixel_adjacent?: boolean | null;
  /** ... with the isolation test (`renderVersion` 15); null for preview
   * data. */
  defects_isolated?: boolean | null;
  /** ... with its rule for dead photosites in busy texture (`renderVersion`
   * 16); null for preview data. */
  defects_texture?: boolean | null;
  /** ... with the rule for dead photosites at black and the colour-ratio
   * repair (`renderVersion` 17); null for preview data. */
  defects_black?: boolean | null;
  /** ... with the looser line guard at black and the green colour-ratio
   * repair (`renderVersion` 18); null for preview data. */
  defects_cross?: boolean | null;
  /** ... with the median of three repairs for dead photosites
   * (`renderVersion` 19); null for preview data. */
  defects_median?: boolean | null;
  /** The `sourceFrameVersion` a first edit on what is shown carries when it
   * is not the newest (image_loader.rs `new_edit_frame`: offline, on
   * previews of an older frame); null otherwise. */
  new_edit_frame?: number | null;
  /** The source was developed with unbiased blacks (`renderVersion` 8);
   * null for preview data. */
  unbiased_black?: boolean | null;
  /** ... and with the masked border's black beyond 3 extra levels
   * (`renderVersion` 11); null for preview data. */
  border_black?: boolean | null;
  /** ... and with the shadows' means over 13 × 13 blocks (`renderVersion`
   * 26); null for preview data. */
  wide_black?: boolean | null;
  /** The source's clipped colours were rebuilt from colour ratios
   * (`renderVersion` 9); null for preview data. */
  highlight_ratios?: boolean | null;
  /** The source DNG's lens warp moved the camera planes (`renderVersion`
   * 14); null for preview data and for files whose decode it never changes
   * (no lens warp with different coefficients per plane). */
  camera_plane_warp?: boolean | null;
  /** The RAW was developed in non-negative sensor-linear camera RGB
   * (`DecodeVariant::raw_transmission`) for an active film negative
   * conversion; null for preview data or non-RAW files. */
  raw_transmission?: boolean | null;
  /** The RAW data could not be developed; the camera's embedded preview is
   * shown. */
  developed_from_preview?: boolean;
  unsupported_nikon_high_efficiency?: boolean;
  /** ... and a camera sample could help (not for a format no open decoder
   * reads): Develop offers camera help. */
  camera_help?: boolean;
}

/** Which preview an offline photograph shows: its 1:1 preview (full
 * resolution) or its Standard preview (about screen size). */
export type OfflinePreview = 'full' | 'standard';

/** A preview build (`BuildProgress` in proxy_worker.rs). */
export interface PreviewBuildProgress {
  done: number;
  total: number;
  running: boolean;
  stopped: boolean;
  skipped: number;
  failedCount: number;
  failed: Array<{ path: string; reason: string }>;
}

export interface SelectedImage {
  exif: { [key: string]: string } | null;
  group_id?: string | null;
  height: number;
  isRaw: boolean;
  /** Source and recipe are in: the photograph is shown and can be edited
   * (from its preview proxy before the full decode, as in Capture One). */
  isReady: boolean;
  /** A preview proxy is the native source until the full decode. */
  isPreviewReady?: boolean;
  /** The full RAW decode is in (full-resolution rendering; commands that
   * need it wait for it natively). */
  isDecoded?: boolean;
  /** AI Denoise amount the decoded source carries (0 … 100). */
  aiDenoise?: number;
  /** Its `aiDenoiseVersion` (missing: 1). */
  aiDenoiseVersion?: number;
  /** Its `aiDenoiseQuality` (missing: 'full'). */
  aiDenoiseQuality?: AiDenoiseQuality;
  /** The camera's crop for each frame version, which new recipes start
   * with (src/utils/cameraCrop.ts; RAWs only). */
  cameraCrops?: CameraCrops;
  /** Its camera and the develop defaults it gets now (`develop_defaults_for`,
   * src/utils/developDefaults.ts): what Reset and a slider's reset go back to. */
  photoDefaults?: PhotoDefaults | null;
  /** An AI Denoise amount that failed for this source (not retried). */
  aiDenoiseFailed?: number;
  /** The `aiDenoiseVersion` that failed with it (missing: 1). */
  aiDenoiseFailedVersion?: number;
  /** The `aiDenoiseQuality` that failed with it (missing: 'full'). */
  aiDenoiseFailedQuality?: AiDenoiseQuality;
  /** The pixels are a skipped sensor's rawler decode that stands in for the
   * recipe's AI Denoise although Apple RAW 9 would develop it without
   * (`ai_denoise_stand_in`): developed again when AI Denoise is off. */
  aiDenoiseStandIn?: boolean;
  /** Decode preferences (linear RAW mode, preprocessing, Apple RAW 9) changed
   * since the source was developed: the revision (a count of the changes) to
   * develop it again for (`decode-preferences-changed`); 0 or missing: none. */
  decoderStale?: number;
  /** The decoded source was developed for the multi-scale colour noise
   * filter (`colorNoiseMultiscale` in src/utils/adjustments.ts); unknown for
   * preview data. */
  colorNoiseMultiscale?: boolean;
  /** A colour noise filter the source failed to develop for (not retried). */
  colorNoiseMultiscaleFailed?: boolean;
  /** The decoded source was developed with the second dead-photosite test
   * (`deadPixelAdjacent` in src/utils/adjustments.ts); unknown for preview
   * data. */
  deadPixelAdjacent?: boolean;
  /** A dead-photosite test the source failed to develop for (not retried). */
  deadPixelAdjacentFailed?: boolean;
  /** The decoded source was developed with the isolation test for hot and
   * dead photosites (`defectsIsolated` in src/utils/adjustments.ts); unknown
   * for preview data. */
  defectsIsolated?: boolean;
  /** An isolation test the source failed to develop for (not retried). */
  defectsIsolatedFailed?: boolean;
  /** The decoded source was developed with the isolation test's rule for
   * dead photosites in busy texture (`defectsTexture` in
   * src/utils/adjustments.ts); unknown for preview data. */
  defectsTexture?: boolean;
  /** A texture rule the source failed to develop for (not retried). */
  defectsTextureFailed?: boolean;
  /** The decoded source was developed with the rule for dead photosites at
   * black and the colour-ratio repair (`defectsBlack` in
   * src/utils/adjustments.ts); unknown for preview data. */
  defectsBlack?: boolean;
  /** That rule the source failed to develop for (not retried). */
  defectsBlackFailed?: boolean;
  /** The decoded source was developed with the looser line guard at black
   * and the green colour-ratio repair (`defectsCross` in
   * src/utils/adjustments.ts); unknown for preview data. */
  defectsCross?: boolean;
  /** That rule the source failed to develop for (not retried). */
  defectsCrossFailed?: boolean;
  /** The decoded source was developed with the median of three repairs for
   * dead photosites (`defectsMedian` in src/utils/adjustments.ts); unknown
   * for preview data. */
  defectsMedian?: boolean;
  /** That rule the source failed to develop for (not retried). */
  defectsMedianFailed?: boolean;
  /** The decoded source was developed with unbiased blacks (`unbiasedBlack`
   * in src/utils/adjustments.ts); unknown for preview data. */
  unbiasedBlack?: boolean;
  /** A black handling the source failed to develop for (not retried). */
  unbiasedBlackFailed?: boolean;
  /** The decoded source was developed with the masked border's black beyond
   * 3 extra levels (`borderBlack` in src/utils/adjustments.ts); unknown for
   * preview data. */
  borderBlack?: boolean;
  /** A border black handling the source failed to develop for (not retried). */
  borderBlackFailed?: boolean;
  /** The decoded source was developed with the shadows' means over 13 × 13
   * blocks (`wideBlack` in src/utils/adjustments.ts); unknown for preview
   * data. */
  wideBlack?: boolean;
  /** A wide black handling the source failed to develop for (not retried). */
  wideBlackFailed?: boolean;
  /** The decoded source's clipped colours were rebuilt from colour ratios
   * (`highlightRatios` in src/utils/adjustments.ts); unknown for preview
   * data. */
  highlightRatios?: boolean;
  /** A highlight rebuild the source failed to develop for (not retried). */
  highlightRatiosFailed?: boolean;
  /** The decoded DNG's lens warp moved the camera planes (`cameraPlaneWarp`
   * in src/utils/adjustments.ts); unknown for preview data and for files
   * whose decode it never changes (`warpPlanesMatter`). */
  cameraPlaneWarp?: boolean;
  /** A lens warp the source failed to develop for (not retried). */
  cameraPlaneWarpFailed?: boolean;
  /** The decoded RAW was developed in non-negative sensor-linear camera RGB
   * (`isNegativeActive`); unknown for preview data and non-RAW files. */
  rawTransmission?: boolean;
  /** A raw-transmission mode the source failed to develop for (not retried). */
  rawTransmissionFailed?: boolean;
  /** The RAW is offline: the photograph shows (and is edited on) this preview. */
  offline?: OfflinePreview | null;
  unsupportedNikonHighEfficiency?: boolean;
  metadata?: ImageMetadata | null;
  original_base64?: string;
  path: string;
  thumbnailUrl: string;
  thumbnailSource?: 'embedded';
  width: number;
}

/** Whether the viewer can render the photograph (proxy or full decode). */
export const canRenderSource = (image: SelectedImage | null | undefined): image is SelectedImage =>
  Boolean(image?.isReady || image?.isPreviewReady);

export interface SortCriteria {
  key: string;
  label?: string;
  order: string;
}

export interface SupportedTypes {
  nonRaw: Array<string>;
  raw: Array<string>;
}

export enum LibraryDisplayMode {
  Grid = 'grid',
  Cull = 'cull',
  List = 'list'
}

export enum ThumbnailSize {
  Large = 'large',
  Medium = 'medium',
  Small = 'small'
}

export interface TransformState {
  positionX: number;
  positionY: number;
  scale: number;
}

export interface UiVisibility {
  filmstrip: boolean;
  leftPanel: boolean;
  rightPanel: boolean;
  quickFilter?: boolean;
  /** The Studio workspace's layout per module (`src/utils/panelLayout.ts`). */
  modules?: Partial<Record<WorkspaceModule, Partial<ModuleLayout>>>;
  /** Develop's filmstrip: under the photograph or docked in a side column. */
  filmstripDock?: Partial<FilmstripDock>;
}

export interface CollapsibleSectionsState {
  basic: boolean;
  color: boolean;
  curves: boolean;
  details: boolean;
  effects: boolean;
}

export interface AdjustmentLayout {
  collapsedTools?: string[];
  hiddenSections?: string[];
  hiddenTools?: string[];
  openSections?: Partial<CollapsibleSectionsState>;
  sectionOrder?: string[];
  toolOrder?: Record<string, string[]>;
}

/** A vectorscope target: a primary or secondary at `percent` of full signal (`VectorscopeTarget` in scopes.rs). */
export interface VectorscopeTarget {
  name: string;
  percent: number;
  x: number;
  y: number;
}

/** Scope images from `analytics-update`: each the id of its PNG on the `rawtonic-scope` scheme, empty when not computed (`WaveformUpdate` in scope_images.rs). */
export interface WaveformData {
  /** Analytics generation of this plot, attached when the event arrives. */
  generation?: number;
  height: number;
  luma: string;
  rgb: string;
  parade: string;
  vectorscope: string;
  width: number;
  vectorscopeTargets?: Array<VectorscopeTarget>;
  skinLineDegrees?: number;
  /** The zoom the vectorscope image was counted at (1 or 2): targets, skin
   * line, ring and markers are drawn at it. */
  vectorscopeZoom?: number;
  /** The skin range (VSC1, from the NIST skin reflectance data): its hue
   * angles (degrees counter-clockwise from +Cb) and its saturation limit
   * (the radius of skin at full luma, in vectorscope pixels at 1×) in the
   * shown space. */
  skinRange?: { fromDegrees: number; toDegrees: number; radius: number };
  /** The rim gauge: per 5° of hue (bin k from k × 5° counter-clockwise
   * from +Cb), the share of the frame's pixels the renderer marked as
   * clipping a channel (the clipping warnings' test) that keep that hue. */
  rimClipping?: Array<number>;
  /** Whether the vectorscope image carries a pinned reference photo's trace
   * (edit in azure, reference in orange, overlap in white; VSC2). */
  hasReference?: boolean;
}

/** Per-channel 256-bin histogram of the rendered preview (`HistogramData` in scopes.rs). */
export interface HistogramData {
  /** Analytics generation of this plot, attached when the event arrives. */
  generation?: number;
  blue: Array<number>;
  green: Array<number>;
  luma: Array<number>;
  red: Array<number>;
  /** Red, green, blue, luma: factors that draw the per-channel bins on one
   * scale (`displayHistogramBins`). */
  displayScale?: [number, number, number, number];
  clippedShadows?: boolean;
  clippedHighlights?: boolean;
  /** Which of red, green, blue reach code 0 / code 255. */
  shadowChannels?: [boolean, boolean, boolean];
  highlightChannels?: [boolean, boolean, boolean];
}

export type AlbumItem = Album | AlbumGroup;

export interface Album {
  type: 'album';
  id: string;
  name: string;
  icon?: string;
  images: string[];
}

export interface AlbumGroup {
  type: 'group';
  id: string;
  name: string;
  icon?: string;
  children: AlbumItem[];
}
