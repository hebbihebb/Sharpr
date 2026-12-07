# Workflow Parity Checklist

The abilities every later change must keep (D56; Workbench proving gate 1). Performance is checked separately with `tools/baseline.py` (`development.md`, Performance Baselines).

**How to use it:** run the automated checks, then do the manual steps for any gap the change comes near. All of them work on temporary fixtures. Never do a manual step that writes files in the real library.

```bash
# from sharpr/
./check.sh                       # unit and data-path tests
# then the GTK suite off screen, with the variables from development.md, Tests:
python3 ../tools/gtk-offscreen.py -- cargo nextest run --run-ignored ignored-only -E 'test(gtk_tests)'
```

Tests marked **GTK** are in `src/ui/window/gtk_tests.rs`; the others are unit tests in the module named.

## 1. Folders and multiple roots

| Ability | Covered by |
| --- | --- |
| Folder tree lists image folders, skips hidden ones | GTK `a_broad_root_lists_image_folders_without_hidden_ones`; `ui::sidebar` `scan_lists_nested_image_folders_and_skips_hidden_ones` |
| Second root: listed, searched, turned off, removed without touching files | GTK `a_second_root_is_listed_below_the_first_and_removing_it_only_forgets_it`; `config::settings` `added_roots_survive_reload_and_keep_the_library_identity`, `overlapping_roots_are_rejected_with_the_root_named`; `model::library` `whole_library_scan_covers_every_root_and_their_disabled_folders` |
| Disabled folders excluded everywhere | `model::library` `whole_library_scan_finds_unindexed_images_and_excludes_disabled_subtrees`; `buckets` `relink_leaves_disabled_and_outside_root_members_and_candidates_untouched`; `detail_index` `a_pass_measures_each_fingerprint_once_and_skips_disabled_folders`; GTK `root_scope_changes_wait_for_cleanup_without_blocking_gtk` |
| Rapid navigation and folder switching end on the latest view | GTK `rapid_navigation_and_folder_switch_preserve_latest_view`; `thumbnails::worker` generation tests |
| Outside changes are noticed | GTK `folders_and_images_made_outside_sharpr_are_noticed`, `a_folder_made_in_the_move_chooser_is_listed_and_indexed` |
| Rename, move and duplicate keep bytes and buckets, never overwrite | GTK `rename_from_the_menu_types_over_the_name_and_keeps_the_extension`, `internal_rename_keeps_buckets_when_the_old_filename_is_reused`, `file_actions_add_their_results_to_the_open_folder`; `file_ops` `rename_within_dir_never_replaces_an_existing_file`; `file_jobs` `copies_and_duplicates_leave_the_source_unchanged` |

## 2. Buckets (nesting and re-link)

| Ability | Covered by |
| --- | --- |
| Add to bucket, open a bucket, search inside it | GTK `scoped_search_restores_folder_and_bucket_and_crop_dialog_renders`, `repeat_bucket_and_expanding_info_preserve_originals`, `late_bucket_write_preserves_newer_search_and_navigation` |
| Nesting: parents show sub-bucket members; rename, reparent, delete | `buckets` `parents_show_sub_bucket_members_and_keep_their_own_on_child_removal`, `rename_reparent_and_delete_handle_members`; `library_index` `reparent_collection_allows_subtrees_but_rejects_cycles`, `delete_collection_removes_subtree`. **Gap 1 (interface)** |
| Re-link: members follow moved and edited files by content | `buckets` `relink_fills_fingerprints_and_follows_moved_and_edited_files`, `a_member_moved_outside_sharpr_is_found_by_content_never_by_name`; GTK `a_member_moved_outside_sharpr_shows_in_the_open_bucket`, `moving_an_image_out_of_an_open_bucket_keeps_the_bucket` |
| Missing members are kept while they may come back | `buckets` `missing_members_stay_while_they_may_come_back`, `a_member_gone_from_the_library_leaves_its_buckets_after_a_pass` |
| Upgrade and tag conversion keep every member | GTK `bucket_upgrade_is_deferred_until_after_window_construction_and_preserves_data`, `failed_bucket_upgrade_preserves_data_and_keeps_bucket_controls_disabled`, `unused_tags_are_offered_as_buckets`; `buckets` `migration_keeps_every_member_and_leaves_tags_untouched` |
| Edits buckets collect originals and copies | GTK `edits_collect_originals_and_copies_in_buckets` |

## 3. Search, filter chips and Show Similar

| Ability | Covered by |
| --- | --- |
| Search a folder or bucket and Escape back to it | GTK `scoped_search_restores_folder_and_bucket_and_crop_dialog_renders`, `mode_headers_keep_choices_and_restore_search` |
| Filter words become chips, suggestions, negation | `model::search_query` tests; GTK `enter_turns_a_final_minus_word_into_a_chip` |
| Result order, pages and scope | `ui::window::search_controller` tests; `visual_search::search` `ranking_orders_indexed_candidates_and_counts_coverage`, `a_negative_word_leaves_out_the_most_alike_tenth` |
| Show Similar: Exact, Close, Similar, Whole library, Info's close count | GTK `show_similar_lists_close_images_through_search`; `visual_search::similar` tests |
| Visual search ranks by content | GTK `visual_search_ranks_by_content`. **Gap 2** |

## 4. Compare

| Ability | Covered by |
| --- | --- |
| Keep, Undo (original order restored), survivors stay selected, Done and closing | GTK `compare_narrows_five_images_to_one`; `ui::compare_item` tests |
| Captions, unreadable images, no file changes | GTK `compare_shows_captions_and_errors_in_the_image` |
| Bounded decoding, preview at fit, locked zoom | GTK `compare_bounds_decodes_and_previews_at_fit`; `ui::compare_view`, `ui::compare_page::decodes` tests |

## 5. Crop Copy and batch export

| Ability | Covered by |
| --- | --- |
| PNG, WebP and Original choices from menus, keys, guide and fullscreen | GTK `crop_and_export_choices_cover_menus_guide_fullscreen_and_keyboard`, `export_formats_run_in_the_background` |
| Exact pixels, unique names, source bytes unchanged | `export::batch` `formats_handle_mixed_sources_names_failures_and_original_bytes`, `lossless_export_keeps_every_pixel_and_never_touches_the_original` |
| 16-bit depth, alpha and ICC | `export::batch` `png_crop_and_export_preserve_sixteen_bit_gradient_alpha_and_icc`; `export` `png_and_tiff_crop_preserve_sixteen_bit_pixels_and_alpha`, `jpeg_xl_crop_retains_sixteen_bit_and_float_samples`, `jpeg_xl_crop_stays_jpeg_xl_with_exact_pixels`. **Gap 3 (WebP with alpha)** |
| Orientation and crop framing | `export` `cropping_a_rotated_jpeg_takes_the_displayed_pixels`, `png_exif_orientation_controls_dimensions_and_crop_pixels`; GTK `guide_moves_resizes_and_crops_to_its_frame`, `crop_zooms_with_the_selection_attached` |
| Failure and cancel leave no partial files | `export::batch` `cancelling_keeps_finished_images_and_leaves_no_partial_files`; `export` `removes_partial_output_when_encoding_fails`, `publishing_never_replaces_a_file_that_appeared_meanwhile` |
| AVIF and HEIC keep their format | `export` `avif_and_heic_crops_keep_their_format`. **Gap 4** |

## 6. Find Copies, Trash and Undo

| Ability | Covered by |
| --- | --- |
| Groups copies, ticks nothing, trashes only on request, Compare returns | GTK `copies_are_found_and_trashed_only_on_request`; `copies` tests |
| Files changed since the review are skipped | `file_jobs` `find_copies_trash_skips_files_changed_since_the_review` |
| Filmstrip Trash and Undo; Undo never replaces a newer file | GTK `filmstrip_trash_can_be_undone`; `file_ops` `restore_puts_the_newest_trashed_copy_back`, `restore_never_replaces_a_file_at_the_original_name`; `file_jobs` `the_worker_runs_jobs_in_order_so_undo_follows_its_trash` |
| Undo after a Find Copies trash | **Gap 5** |

## 7. Real detail (D48)

| Ability | Covered by |
| --- | --- |
| `upscaled` chip, Real Detail sort (unmeasured last), Info wording | GTK `real_detail_filter_sort_and_info`; `model::library` `real_detail_sorts_lowest_first_with_unmeasured_last` |
| The estimate itself | `detail` tests; `tools/detail-gate.py` for a change to the estimator |
| Measuring gives way to the filmstrip | GTK `filmstrip_stays_responsive_while_measuring_detail`; `detail_index` `decodes_wait_while_visible_thumbnails_are_queued` |

## 8. Replace with upgrade (D49) and Wallslæd

| Ability | Covered by |
| --- | --- |
| Pairing: exact, weak, several originals | `upgrade` pairing tests |
| Review, one confirmation, swap, Undo restores files and bucket rows | GTK `replace_with_upgrade_full_flow`, `replace_review_focus_keys_and_bucket_view_refresh`; `upgrade` `replace_puts_the_upgrade_in_place_with_buckets_and_undo_restores_all`, `every_failure_point_puts_things_back`, `undo_refuses_when_the_new_file_name_is_taken` |
| The relink pairs sent, on Replace and on Undo | `wallslaed` tests; `file_jobs` `replace_and_its_undo_run_as_jobs` (recorded, not sent) |
| Wallslæd really receives them | **Gap 6** |

## 9. Originals stay byte-identical

Asserted by the export, crop, duplicate, Trash/Undo, Show Similar, clipboard and replace tests above (for example `export::batch` `formats_handle_mixed_sources_names_failures_and_original_bytes`, GTK `export_formats_run_in_the_background`, GTK `clipboard_decode_failure_is_reported_without_changing_the_source`). `tools/baseline.py` also compares the size and modified time of every image under the library roots before and after its runs.

## Gaps and manual steps

Use copies of a few pictures in a temporary library root, with an isolated data directory (`development.md`, Checkpoint Without Replacing The Launcher).

1. **Bucket nesting in the interface.** Only the data layer is tested. Manual: create a bucket and a sub-bucket from the sidebar, add one image to each, open the parent (both show), move the sub-bucket to the top level, delete it; no file changes.
2. **Visual search with the real model.** The GTK test checks ranking only with `SHARPR_TEST_MODEL_DIR` and `SHARPR_LLAMA_SERVER` set; without them it checks the file-name fallback. Run it with both set when search or the runtime changes. The baseline's searches record result counts but do not judge ranking.
3. **WebP output of a transparent image.** No test. Manual: export and Crop Copy a PNG with partial transparency as WebP, lossless; the copy's pixels and alpha match.
4. **AVIF and HEIC.** All four tests (crop, thumbnails, Compare, visual-search preparation) fail on this machine while writing their fixtures through glycin's sandbox (Work Order item 43), so none of them verifies anything until then. The baseline session does open and thumbnail AVIF files; HEIC is unverified. Manual: open an AVIF and a HEIC copy, check thumbnail, viewer and Compare, and Crop Copy each with Original.
5. **Undo after Find Copies.** The GTK test trashes but does not press Undo. Manual: trash an extra copy from Find Copies, press Undo on the toast; the file is back, unchanged.
6. **Wallslæd delivery.** Nothing tests the D-Bus call itself. Manual, with Wallslæd running and a favourite among the test copies only: Replace it with an upgrade of another extension, check that the favourite follows, Undo, check again.
