# Sharpr Manual

Sharpr is a fast, offline image curation instrument for Linux: find, judge, sort and prepare wallpaper-grade images. Visual search runs a model on your own computer, from files you install yourself; its managed runtime uses loopback only. The one thing that can reach another computer is the ComfyUI bridge, which is off until you turn it on and talks only to a server on your own network. Originals are never modified, and nothing is deleted except by moving it to the system trash when you ask.

Every key is listed in the Keys Sheet: press **Ctrl+?** (or Main Menu → Help → Keyboard Shortcuts). It opens on the keys of the mode you are in, and typing filters it.

## Library And Filmstrip

A library is one or more root folders. Main Menu → Library → **Open Library Root…** chooses the first root, keeping your buckets and known files; **Add Library Root…** adds another (Preferences → Library Roots does the same). Each root is a top-level entry in the sidebar, its folder icons in the root's own colour. Right-click a root → **Remove from Library** takes it out while another root remains; its files and buckets stay untouched on disk.

Choose a sidebar folder to load its images, including those in its subfolders. Right-click a folder → **Disable Folder** to leave it out of every scan, search, index and file action; **Enable Folder** brings it back. Thumbnails decode in the background, with visible images first.

**F9** shows or hides the Library. When space is tight it opens over the image. Drag the divider or Tab to it and use the arrow keys. Shift makes larger steps, Home and End go to the limits, and Enter or a double-click restores the default width.

The **breadcrumb** above the viewer says where you are, from the library root or the top bucket down. Click a step to go there; when the window is narrow, the steps that do not fit are in the **…** menu. Click the last step, or press **Ctrl+L**, to go anywhere by name: type part of a folder, bucket or Workbench name, choose with ↑ and ↓, and press Enter. Each result shows the path it sits in, so two folders of the same name can be told apart. Before you type, the list starts with the places you were in last.

**Back** and **Forward**, beside the breadcrumb, go through the places you opened. The mouse's back and forward buttons do the same. A place comes back as you left it: the image you were viewing, the selection, the scroll position, the sort order, and the search if one was running. Sharpr forgets them when it closes.

Click an image to view it. Ctrl-click toggles a mark without changing the preview. Shift-click selects a range from the last clicked image. Ctrl+Shift-click adds a range. Drag from the edge of the filmstrip or the empty area below the images to draw a selection box. Drag a marked image to take the whole group with you.

Use ↑ and ↓ to browse. Hold Shift to extend or shrink the selection, or Ctrl to move focus without changing the marks. Ctrl+Space toggles the focused image. Ctrl+A selects all loaded images.

The **selection strip** shows how many images you marked. Even with one mark, Export, Delete and Add to Bucket use that image. With zero marks those shortcuts have no target. Press Esc to return to the preview. **Compare** appears from two images. **Table** stays at the top of the filmstrip.

The corner readout appears on pointer movement: resolution and format, the below-4K hint, and bucket membership. Hover expands that same card into Info; leaving collapses it. Click or Ctrl+I pins it; Escape closes it. Right-click the large image for the same menu as the filmstrip; Shift+F10 or Menu opens it from the keyboard, also in fullscreen.

| Key | Action |
| --- | --- |
| Alt+← / Alt+→ | Previous / next image |
| Ctrl+L | Go to a folder, bucket or the Edit Bench by name |
| Alt+Shift+← / Alt+Shift+→ | Back to the last place / forward again |
| Scroll | Zoom in / out at the pointer |
| Ctrl+0 | Fit the image to the viewer |
| Ctrl+F, or start typing | Search: describe images, or type filters such as 4k, png, 16:9 or upscaled |
| Ctrl+B / Ctrl+Shift+B | Add to a bucket / to the last bucket again |
| Ctrl+Shift+C | Compare the selection |
| Alt+T | Put the folder, bucket, Edit Bench, search or selection on the Table |
| Ctrl+A | Select all images shown |
| Shift+↑ / Shift+↓ | Extend or shrink the selection (Ctrl+Shift adds) |
| Ctrl+↑ / Ctrl+↓ | Move focus without changing the selection |
| Ctrl+Space | Toggle the focused image in the selection |
| Ctrl+E | Edit the picture |
| Ctrl+Shift+E | Export the selection |
| Ctrl+I | Image info |
| Ctrl+Z | Undo the action on the receipt line, while it shows |
| F9 | Show or hide the Library sidebar |
| Double-click or F11 | Fullscreen presentation |
| Escape | Close Info, then search, then the selection, then fullscreen |
| Delete | Move the selection to the trash |

**The receipt line.** What an action did appears in one line at the foot of the viewer, for example `Moved 3 files to Edit Bench   Open Ctrl+⇧O   Undo Ctrl+Z   ·12s`. Its buttons act on that action; while it shows, **Ctrl+Z** in Browse runs its Undo and **Ctrl+Shift+O** its Open. The countdown says how long Undo stays. When it is gone, it is gone: Ctrl+Z never reaches back to an older action. Long jobs, such as an export or moving many files, show their progress there with **Cancel**. **×** dismisses it.

## Visual Search

Start typing anywhere, or press Ctrl+F, and describe what you are looking for: `mountains at dusk`, `woman on a sofa`, `watercolor`. Search covers the current folder or bucket unless **Whole library** is on. Images whose file names contain the words and every strong visual match come first, together, in the sort order you chose. **Show More** adds weaker matches below them, closest first, 200 at a time. With no strong match, the closest 200 show at once, closest first. The line under the search box says how well the results match and how much of the library is indexed ("4,210 of 5,812 images indexed"); "Only weak matches" means the words may not fit anything there. Weak matches are never shown as if they were good ones.

Filter words such as `4k`, `png` or `16:9` become chips and narrow the results first. Put `-` in front of a word to leave things out: `tower -water` finds towers without the images that look most like water (and files named after it), `-png` leaves out PNGs, and `-16:9` leaves out 16:9 images. Each becomes a "Not …" chip when you type a space after it or press Enter; click it to edit it as text again. A minus word leaves out the tenth of the library that looks most like it; two minus signs (`tower --water`) leave out the 30% most like it, at the cost of hiding some good results too.

Whole-library results say how they relate to Work: a small label over the thumbnail reads `Workspace <name>` for a file in a workspace (`On Edit Bench` on an older flat bench), the same for an image sent home from it, `Copy in workspace <name>`, or `Near-duplicate here` (in the warning colour) for a leftover original beside its edit. Files under a `rejected/` folder in Work come after every other result. Type `-work` to leave Edit Bench files out; it becomes a "Not in Work" chip.

**Show Similar** (Ctrl+Shift+S, or the image menu) finds the pictures that look like that one, over the folder or bucket you're in or the whole library when **Whole library** is ticked. A "similar to …" chip shows the image, which comes first. **Exact** lists versions of the picture: copies, and resized, converted, cropped or edited ones. **Close** adds the nearest pictures, at least a dozen, and whole series that stand out, such as bursts and AI variants. **Similar** (the default) lists every other picture closest first, 200 at a time. Info says how many pictures across the library stand out as close to the image, such as "6 close images"; click it for Show Similar at Close over the whole library.

With several images selected, the image menu offers **Show Similar to N Images**: pictures close to the group as a whole. Right-click a bucket → **Find More Like This Bucket…** does the same with its images, over the whole library, leaving out the ones already in it.

**Sorting by look.** Three entries in the Sort and Filter menu order the images you are viewing by what they show. **Distinct First** puts the most different pictures first, so near-repeats and series fall to the end. **Least Alike** starts with the images that fit the others least, to find what doesn't belong in a bucket. **Brightness** orders them by how light or dark they are. The first two need the visual-search index.

Visual search needs the EmbeddingGemma 2 model, installed once into the model folder shown in Main Menu → Library → Library Overview…, which also shows indexing progress and can rebuild the index. Indexing runs in the background at the lowest priority, on the graphics card when a GPU build is installed (Preferences → Use Graphics Card): about 20 minutes for 6,000 images, against several hours on the processor. Until the model is installed, or before any images are indexed, search matches file names only and says so.

## Buckets

Buckets are hand-picked groups of images; the files stay in their folders. A bucket remembers each image by its content, so it keeps it after the file is moved or renamed outside Sharpr. Add the selection with Ctrl+B or by dragging it onto a bucket in the sidebar; Ctrl+Shift+B adds to the last bucket again. To keep search results, click **Add to Bucket…** under the search box: with images selected it adds those, otherwise it offers the strong matches or everything shown. Right-click a bucket to rename it, change its colour, move it into another bucket, open it on the Table, or delete it (its images stay).

**Edits** buckets made by earlier versions stay as they are; new edits go to the Edit Bench instead.

When opening an older library, **Preparing library…** may appear while Sharpr backs up and upgrades its buckets in the background. If that fails, the receipt line explains why: browsing stays available and bucket controls stay off until the upgrade succeeds. Tags are retired: Main Menu → Help → Library Maintenance → **Turn Tags into Buckets…** offers each old tag as a bucket, and **Remove Old Automatic Tags…** clears the format and resolution tags Sharpr once added (a backup is made first).

## Edit

Press Ctrl+E, or right-click a picture and choose **Edit**. The picture stays where it is and the tools open beside it. The filmstrip keeps working: choose another picture, or press Page Up and Page Down, to edit that one.

**Shape.** **16:9** (D), **Phone** for a Galaxy S25 (P), **Free** (F) and **More** choose a crop; choosing the same one again removes it. Drag the selection or its corners, or use the arrows (Shift resizes, Alt takes ten steps). X turns the selection on its side, `[` and `]` turn the picture, H flips it, C centres the selection, and **Straighten** levels it; double-click the word to set it back to 0. Scroll zooms, and dragging outside the selection moves the view. Hold M to see the original.

**Save** (Ctrl+S) changes the picture in its own folder. Its original is kept first, in **Sharpr Originals** in your Pictures folder, and stays there until you remove it yourself. Open the picture in Edit again and the whole original is still there around your crop, so you can change it without losing quality. **Restore original** puts the exact original file back. Ctrl+Enter saves and opens the next picture with the same shape.

**The big button says what it will do.** With a phone shape it makes a new picture in **Wallpapers for Phone** and leaves this one alone; **Replace instead** saves over it. **Save copy…** (Ctrl+Shift+E) makes a separate file anywhere. PNG and JPEG can be saved in place. For other formats, animations and a few special files, the button offers a copy and says why.

**Nothing is dropped silently.** Leaving a changed picture asks: **Save**, **Discard** or **Keep editing**. A shape Sharpr suggested and you never touched doesn't ask. Undo (Ctrl+Z) steps back through your changes, and just after a save takes the save back.

## Edit Bench

The **Edit Bench** is for making several versions of a picture. Its folder is **Sharpr Edits** in your Pictures folder (inside a library root; you can choose another). Each image you edit gets a **workspace** of its own there: a folder named after it, holding the original in `originals/` and every version made from it.

**Put it there first.** Right-click an image and choose **Put on Edit Bench** (Ctrl+Shift+W; also on a Table card). The original moves into a fresh workspace, remembering where it came from, and the workspace opens on its own Table. Doing this with several images makes a workspace for each and shows the Edit Bench. Dragging images onto the Edit Bench row moves them the same way without leaving where you are. An image already in a workspace stays where it is.

**Edits stay in the workspace.** Inside a workspace the image menu shows every edit tool in one place: **Crop Copy…**, **Duplicate**, each **ComfyUI preset**, and **Export…**. Each puts its result in a subfolder of the workspace (`cropped/`, `duplicated/`, the preset's folder, or the one you name in Export, such as `compressed/`). Outside a workspace the menu shows **Edit**, **Put on Edit Bench** and **Export…**. The view follows to the workspace with the new image selected. If you have moved on meanwhile (typing, cropping something else, another folder), you stay where you are and the receipt line offers **Open**. **Undo Ctrl+Z** on the receipt moves the new image to the trash, puts the original back in its folder, removes the emptied workspace, and takes you back there. An edit that fails or is cancelled puts the original back by itself. An original on another drive stays where it is; its edits still get a workspace.

**The Edit Bench lists workspaces.** Its row in the sidebar opens one cover per workspace, newest first, labelled with the workspace's name; hover for how many images it holds. Double-click a cover (or press Enter in the filmstrip), or press Alt+T, to open that workspace on its own Table, where your piles are kept. Inside a workspace, each original comes first and its versions follow, oldest first, each labelled with what made it: `Original`, `Crop`, `Upscale · from Crop`, `Export`. A file another program saved in a workspace belongs to that workspace's original. The chips above the filmstrip show one subfolder of the workspace at a time (**All · originals · cropped · …**); **+** adds a subfolder.

**Edits made in another program.** If ChatGPT, Photoshop or a website gave you an edited version, right-click it (in Downloads, for example) and choose **Add as Edit of…**. Sharpr suggests the library images it looks most like; pick the original, or use **Choose File…**, then press **Add & Compare**. You can also start from the original with **Add External Edit…**. A copy of the edit goes into the original's workspace, in `edited/`, and the two open in Compare; the file you added stays where it is. Keep the edit there and press **Use This Edit…** to put it in the original's folder under the original's name. You can add as many edits of one image as you like. **Undo** on the notice, shown when Compare closes, takes the copy out again.

**Taking a version out.** **Send Home…** (Ctrl+Shift+P on one image in a workspace) moves the version you like best into the original's folder, under its own name or, with **Make it the new original**, under the original's name; the original stays in the workspace's `originals/`. You can also drag an image out or use the file manager. **Return Original & Discard Drafts** (right-click) puts the original back in its folder and moves its versions to the trash, with Undo. An image sent home remembers its workspace: the readout shows `↗ <workspace> · 4 images`; click it or press **Ctrl+Shift+O** to go there. If you move an edit out with a file manager and leave its original beside it, a notice under the bar offers **Move original to Edit Bench & link** or **Keep both**. A workspace follows the disk: new files in any subfolder appear, edits saved in place refresh, and deleted files leave.

**Earlier versions.** If you used the `Work` folder in Pictures before, it is still read where it is and nothing in it is moved. Its own flat bench shows as one more cover, **Edit Bench (before workspaces)**, and its older Workbenches keep working as they were, with **Copy Winner Home…** on the flat bench and **Send Home…** in a Workbench.

## Table Mode

The Table is a zoomable, pannable dark canvas for sorting images into piles. Press **Alt+T**, click **▦ Table** on the filmstrip's bar, use Main Menu → View → Table, or choose **Open on Table** on a folder, bucket or the Edit Bench. With two or more images selected it takes those; otherwise the folder, bucket, bench or search results you are looking at. The sidebar and filmstrip step aside; **Done** (Escape or Alt+T) brings everything back as it was.

The bar names the board and says whether its layout is kept: a whole workspace (or an older Workbench) with no chip or search on shows `saved` (or `saving…`, `loading…`, `save failed`); anything else is a `session` board, kept until another board opens or Sharpr quits.

- **Move around:** scroll to zoom at the pointer; Ctrl+drag pans from anywhere, as do dragging empty space and the middle button. **Fit 0** shows everything, **F** zooms to the selection or pile, **Map M** shows a minimap.
- **Select:** click a card, Ctrl-click to add, Shift+drag to lasso, Ctrl+A for all. Arrow keys move between cards and pile heads; Shift+arrows extend the selection.
- **Piles:** drag a card onto another card or a pile, or press **Make Pile G**. A pile's header has its name and a **⋯** menu; **Pile ▾** on the bar offers the same for the focused pile: **Zoom to Pile F**, **Fold / Unfold C**, **Rename Pile… F2**, **Compare Pile**, **Save Pile as Bucket… Ctrl+B** and **Explode Pile ⇧G**. Piles belong to the board; only Save Pile as Bucket makes a bucket.
- **Arrange ▾:** **Auto-Group Loose Cards A** groups cards not in a pile by similarity and leaves your piles alone; **Tidy T** lines things up; **Explode All Piles** dissolves them. A new bench board starts grouped by similarity, sometimes with a suggested pile name (`~ Mountain dawn`), never written to your images.
- **Arrived:** files that appear while the board is open, or that a saved layout doesn't know, wait in the **Arrived** tray at the top right. **Place All** puts them at the view's centre; **Place as Pile** puts them there as one pile; click a row to peek at it.
- **Undo:** Ctrl+Z and Ctrl+Shift+Z undo and redo layout changes only, and say what they undid. A file action (trash, rename, crop, Copy Winner Home) has its own **Undo Ctrl+Z** on the receipt line, which you click while on the Table.
- **Cards:** right-click a card for **Peek Space**, **Compare**, **Show Similar**, **Crop Copy…**, a **ComfyUI Preset**, **Add to Bucket… Ctrl+B**, **Copy Winner Home…** (one card on the bench), **Rename… F2** and **Move to Trash Delete**. **Delete** only ever trashes cards; on a pile it does nothing (⇧G explodes a pile). **Ctrl+B** on cards adds them to a bucket, even inside a pile; on a focused pile head it saves the pile as a bucket. Right-click empty canvas for Fit, Tidy, Auto-Group, Explode All, Place Arrived and Map.

Compare from the Table (Ctrl+Shift+C on two to fifty cards, or a pile's Compare) comes back to the same board with the survivors selected.

## Peek

**Space** on a focused card shows it at full resolution over the board. The bar along its foot reads, for example, `tower.png · 3840×2160   Fit 100 200 400   ‹ ›   Esc`: the zoom buttons (or keys **0**, **1**, **2**, **4**) set the scale, **‹ ›** (or ← →) step to the previous or next card, and **Esc** or Space closes it. Tab reaches every control on the bar. The Arrived tray hides while you peek.

## Compare

Select two to fifty images, then press Ctrl+Shift+C, click **Compare** on the selection strip, or choose **Compare N** on the image menu. Compare shows them two at a time, in filmstrip order, and never changes files.

- **Side by Side**, **Split**, and **Flip** change how the pair is shown. In Split, drag the divider. In Flip, **Space** switches between the two, and only the shown image's caption appears. Space also switches to Flip from the other modes.
- Each image's **caption** sits in its outer corner: the filename, then resolution, format and file size. The resolution of the image with more pixels is marked in the accent colour.
- **Zoom:** scroll to zoom at the pointer, drag to pan, double-click for 100% or back to fit. **Linked zoom** (on by default) keeps both images on the same region, even at different resolutions.
- **Choose** from the thumbnail row under the pair, shown while three or more images remain: click a thumbnail's **L** or **R** half, or Tab into the row, move with the arrows and press **L** or **R** (**Enter** shows it on the right).
- **← Keep Left** or **Keep Right →** keeps that side and dismisses the other image; the next candidate takes its place. These choices never trash files. **Undo Ctrl+Z** brings back the last image dismissed. When one image is left, a line says so.
- **Done Esc** returns to where you came from (browsing, the Table or Find Copies) with the images you didn't dismiss selected.

The side panels make way while Compare is open, and file actions are off. An image that can't be read shows its error in its own half and can't be kept.

## Copies And Resolution

Main Menu → Library → **Find Copies…** looks among the images in view (the open folder, bucket, or search results) and finds exact copies and resized or converted copies of the same picture, such as a 1080p JPEG of a 4K PNG. Crops, mirrored versions and merely similar pictures don't count. Each group lists resolution, format, size and folder, highest resolution first, marked **Keep**. Nothing is ticked: tick what should go, or use **Select All Extras** and **Select None**. A group's **Compare** button opens it in Compare; **Done** brings you back with the dismissed ones ticked. **Move to Trash…** asks first and skips any file that changed since the search. The receipt line then offers **Undo Ctrl+Z**, which puts the files back (on an open Table board too). Finding resized and converted copies needs the visual-search index; without it, only exact copies are found.

Type `below 4k` (or `<1080p`) in search to find low-resolution images; `4k` finds images of at least 3840×2160 in either orientation.

**Real detail.** An image upscaled earlier can have 4K pixels but only 1080p of detail. In the background Sharpr estimates how much detail each image really holds, shown in Info ("Real detail ≈ 1920×1080 · looks upscaled"). Images with too little texture say "can't tell", and images under about 1120 pixels on the short side are too small to measure. Type `upscaled` (or Sort and Filter → Looks Upscaled) for images whose detail is clearly below their pixel size; `4k upscaled` finds fake 4K. Sort and Filter → Real Detail puts the lowest detail first. AI upscalers that invent new fine detail can come out as full detail.

## Replace Originals

For upscales or edits made outside Sharpr and saved in ordinary folders, right-click a folder or bucket in the sidebar and choose **Replace Originals From This Folder…** or **Replace Originals From This Bucket…** (not offered on disabled folders or empty buckets). On the Edit Bench, use Copy Winner Home instead. Sharpr finds each new image's original through the visual-search index: only a strong match (a resized, converted or lightly cropped version of the same picture) is proposed. When several images could be the original, you choose. Images with no strong match are listed with the reason, and **Pick original…** reviews one beside its closest images, each labelled **weak match**; nothing is ever paired for you.

The review is Compare in replace mode. Captions read **ORIGINAL** and **UPGRADE** with each file's name, so you always know which is which; **Replace** stays off until both previews have loaded. **Replace R** chooses the upgrade, **Skip S** leaves both, **Keep Both B** keeps both where they are, and **Ctrl+Z** goes back one image. **Done Esc** ends the review early; images not reached are skipped.

Nothing changes until you confirm the list at the end. Each upgrade then moves into its original's folder under the original's name with its own extension (`sunset.jpg` becomes `sunset.png`), takes over the original's buckets, and the original goes to the system trash. **Undo** on the receipt line puts the files, their places and their buckets back. Files that changed after the preview are skipped, and so is a pair on another drive. If Wallslæd is running, its favourites and "never show" choices follow the file.

## ComfyUI Bridge

If you run ComfyUI on this computer or another one on your network, Sharpr can send it an image and collect the result. It is off by default, and it accepts only `http://` addresses on this computer or your local network. The Flatpak has no network access, so the bridge needs the native build.

- In ComfyUI, export a workflow in API format (Workflow → Export (API)) into `~/.config/sharpr/comfy-workflows/`. Each file becomes one preset.
- In Preferences → **ComfyUI Bridge**, turn on **Enable LAN ComfyUI Bridge** and enter the server's address. **Test** checks the connection; **Open Folder** opens the presets folder.
- Right-click an image or a Table card and choose the preset under **ComfyUI Preset**.

The receipt line shows progress with **Cancel**. The original moves into its workspace as the run starts, and the result lands beside it in a subfolder named after the preset, with **Undo** like any other edit; cancelling or a failure puts the original back. The image you sent is never changed. Compare the result and use Copy Winner Home as with any other edit.

Sharpr finds the nodes to fill in by itself when the workflow has one `LoadImage` and one `SaveImage`. Otherwise, title the nodes in ComfyUI: `SHARPR_INPUT`, `SHARPR_MASK`, `SHARPR_OUTPUT` and `SHARPR_SEED`. A file `<workflow>.preset.json` beside the workflow can set its label, output subfolder and node numbers.

**Clean.** A preset that needs a mask, such as logo removal, first opens the image with a **CLEAN** bar. Cover what should go with **Box R** or **Brush B** (`[` and `]` change the brush size), then **Run Enter**. **Undo Ctrl+Z** takes back the last stroke, **Clear** all of them, and **Cancel Esc** leaves without sending anything.

## Export And Crop

Select images and press Ctrl+Shift+E, or choose **Export…** on the image menu. **Format** starts at **PNG**, with **WebP** and **Original** as alternatives; WebP offers lossless (the default) or a lossy quality. **Destination** starts at **Edit Bench** every time, with the subfolder to use (`exported`, or `compressed` for WebP and Fit Within, until you type your own): the copies go into the image's workspace and an original not yet in one moves beside them, as with any edit. Several images outside a workspace go into one new workspace for the batch, `Export <date time>`. **Folder only** writes the copies straight to a folder (**Wallpapers** is one click) and leaves the originals where they are. Optionally **Fit Within** a size such as 3840×2160, which only shrinks larger images. Progress shows on the receipt line with **Cancel**, which keeps finished images and leaves no partial file. Each copy has a unique name; originals never change.

**Precision and colour.** PNG keeps 8/16-bit samples, transparency, compatible ICC profiles and PNG colour chunks; pixels are saved upright. JPEG XL, AVIF and HEIC colour-profile metadata is not copied, and AVIF/HEIC decode at 8-bit. PNG cannot hold floating-point/HDR values and says so rather than quantizing them. WebP is 8-bit and drops colour profiles. Original JPEG, AVIF and HEIC outputs are re-encoded at maximum quality.

**16:9 Guide** (Ctrl+G) outlines the largest 16:9 area over the image and dims the rest. Drag a corner to resize it or its outline to move it. While it shows, Ctrl+Shift+G opens Edit with a 16:9 crop on the guide. Both the guide and a 16:9 crop start on the subject when it clearly sits to one side. The guide changes no files.

**Cropping.** Ctrl+Shift+G and Ctrl+Alt+G open Edit with a 16:9 or a phone crop. On the Edit Bench and the Table the same keys are **Crop Copy…** and **Crop for Phone…**, which make a new version and crop in the viewer at full size. The bar shows **CROP**, the shape presets (**16:9** desktop, **Phone** for Galaxy S25 19.5:9, **Free**, and **More** with 16:10, 21:9, 3:2, 4:3 and 1:1), an orientation turn button, live pixel dimensions, the format, the destination, **Cancel Esc** and **Save Copy Enter**. Press **D** for 16:9, **P** for Phone, **F** for Free and **X** to turn between portrait and landscape (16:9 becomes 9:16). Drag the selection or its corners, or use the arrows to move it, Shift+arrows to resize it, and Alt for ten steps at a time. **C** centres the selection without changing its size. Crop Copy starts on the 16:9 guide when shown or on detected borders; Crop for Phone opens at Fit on the phone frame (inside any detected borders). Switching shapes frames the subject automatically until you move or resize the box. Save Copy writes the selected full-resolution pixels to the image's workspace without resizing; click the destination on the bar to save to a folder instead, leaving the original where it is.

**Bars and borders.** Sharpr notices plain bars or a border around a picture. Info then shows the size of the content inside, and Crop Copy starts on that content unless the 16:9 guide is showing. Type `bordered` in search to find these images, or `-bordered` to leave them out.

## File Actions

**Copy Files (Ctrl+Alt+C)** puts the selected files on the clipboard. For a move within Sharpr, use **Cut Files (Ctrl+X)**. Cut images dim until you press Escape, replace the clipboard, or move them. Open an enabled library folder and press **Ctrl+V**. Other applications receive copies only. Pasting copied files into an Edit Bench workspace copies them in as edits; files you cut move there.

Drag images to a folder to copy them, to a bucket to add membership, or to the Edit Bench to move each into a workspace of its own. Hold the drag over the Library button to reveal hidden destinations. Files from the file manager must already be in an enabled library folder. Use the folder itself as the destination instead of a filtered search.

**Rename… (F2)** opens with the name selected, ready to type over; the extension stays as a chip beside it (click the chip to change it too). **Duplicate (Ctrl+D)** (into the image's workspace, or beside the original when there is no bench), **Copy to Folder…** and **Move to Folder…** never replace an existing file: new files get free names such as `name (copy)`. Rename and Move carry bucket membership with the file. **Copy Image (Ctrl+C)** prepares the full image in the background. **Move to Trash (Delete)** moves files to the system trash with **Undo Ctrl+Z** on the receipt line; nothing in a disabled folder is touched.

## Preferences And Help

Preferences holds the library roots, the graphics-card indexing setting and the ComfyUI bridge. Library Overview holds counts, indexing progress and the model folder. Main Menu → Help offers the Keys Sheet, this guide, About, and the legacy tag maintenance tools.
