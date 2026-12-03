// SPDX-License-Identifier: AGPL-3.0-or-later

// Keep shared boot CSS in its existing evaluation order independently of
// optional widget exports. App-specific and lazy view CSS live in their
// component owners so initial Web/Admin bundles stay lean.
import "./annotation.css";
import "./structure-tree.css";
import "./media-lightbox.css";
import "./page-shell.css";
import "./document-viewport.css";
import "./resize-panel.css";
import "./safe-area.css";
import "./split-view.css";
import "./surface-list.css";
import "./toolbar-surface.css";
import "./drag-handle.css";
import "./dnd/drop-indicator.css";
import "./audio-player.css";
import "./masonry.css";

import "./command-combobox.css";
