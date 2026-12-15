//! Application services

pub mod album_suggestions;
pub mod assistant;
pub mod burst_detector;
pub mod cache_location;
pub mod camera_names;
pub mod circle;
pub mod collage_picks;
pub mod concepts;
pub mod drive_detector;
pub mod duplicate_detector;
pub mod exclusions;
pub mod exif_extractor;
pub mod face_processor;
pub mod geocoding;
pub mod image_io;
pub mod image_utils;
pub mod insights;
pub mod install_method;
pub mod journeys;
pub mod junk;
pub mod library_health;
pub mod memories;
pub mod metadata_processor;
pub mod path_util;
pub mod photo_stacks;
pub mod places;
pub mod quality;
#[cfg(feature = "raw")]
pub mod raw_containers;
#[cfg(feature = "raw")]
pub mod raw_preview;
pub mod reindexer;
pub mod same_person;
pub mod scanner;
pub mod scenes;
pub mod search;
pub mod self_replace;
pub mod semantic;
pub mod story;
pub mod takeout_import;
pub mod taste;
pub mod thumbnail;
pub mod title_writer;
pub mod trash;
pub mod update_checker;

pub use burst_detector::{BurstConfig, BurstDetector};
pub use drive_detector::{DriveDetector, DriveInfo};
pub use duplicate_detector::DuplicateDetector;
pub use face_processor::{
    EmbedderRoute, FaceProcessingProgress, FaceProcessingResult, FaceProcessingStage, FaceProcessor,
};
pub use geocoding::GeocodingService;
pub use library_health::LibraryHealth;
pub use memories::MemoryCard;
pub use metadata_processor::MetadataProgress;
pub use photo_stacks::{PhotoStackService, StackRefreshResult};
pub use reindexer::{ApplyResult, IndexChanges, Reindexer};
pub use scanner::ScanProgress;
pub use search::{
    AlbumHit, PersonHit, PlaceHit, SearchResult, SearchService, UnifiedSearchResults,
};
pub use semantic::{
    SemanticIndexCache, SemanticIndexStats, SemanticModelRunner, SemanticSearchService,
    SemanticStatus,
};
pub use thumbnail::{ThumbnailService, ThumbnailSize};
pub use trash::{TrashService, TrashStats};
