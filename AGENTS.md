# OVP Studio releases

For every version, including patches and previews, follow [RELEASING.md](RELEASING.md). Include the documentation work in the release itself, before building installers or publishing the tag.

Review the changes since the preceding published release. Update the README, website, online and offline help, MCP guide, developer kit, release notes and any affected installation, migration, credit or licensing information. Check screenshots and examples against the shipping builds. Preserve accurate historical version requirements and describe unreleased features separately.

Run `python3 scripts/release_docs.py --refresh` after editing sources. Include the generated manual and SDK ZIP in the release commit. Run the check again without `--refresh` from the candidate checkout. For an authorized publication, verify GitHub and Pages with `python3 scripts/release_docs.py --published` and check the actual installers before reporting the release live.
