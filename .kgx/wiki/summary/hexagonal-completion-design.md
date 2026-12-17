# Hexagonal Completion Design

Design to finish the hexagonal split of the phonekit workspace: domain services own every business rule, ports cover the infra seams (ConfigStore, DirectoryScanner, ExifExtractor, LocationHistory, StatusSource), adapters only translate.

Owner crate is phonekit-domain (zero external deps); affected crates are phonekit-infra, phonekit, and phonekit-mac. Key items: [[FileConfigStore]], [[RsyncPhotoSync]], [[OwnTracksIngest]], [[HttpServer]], [[StatusSnapshot]].
