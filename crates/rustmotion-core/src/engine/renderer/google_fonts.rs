use std::path::{Path, PathBuf};

use crate::error::{Result, RustmotionError};

pub fn font_cache_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));

    #[cfg(not(target_os = "windows"))]
    let base = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".cache"))
        .unwrap_or_else(|| PathBuf::from(".cache"));

    base.join("rustmotion").join("fonts")
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RemoteFontPolicy {
    #[default]
    Deny,
    Allow,
}

static REMOTE_FONT_POLICY: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn set_remote_font_policy(policy: RemoteFontPolicy) {
    REMOTE_FONT_POLICY.store(
        policy == RemoteFontPolicy::Allow,
        std::sync::atomic::Ordering::Release,
    );
}

pub fn remote_font_policy() -> RemoteFontPolicy {
    if REMOTE_FONT_POLICY.load(std::sync::atomic::Ordering::Acquire) {
        RemoteFontPolicy::Allow
    } else {
        RemoteFontPolicy::Deny
    }
}

pub fn resolve_google_font(
    family: &str,
    weights: &[u16],
    cache_dir: &Path,
) -> Result<Vec<PathBuf>> {
    refuse_unsafe_family(family)?;
    std::fs::create_dir_all(cache_dir).map_err(RustmotionError::Io)?;

    let slug = family_slug(family);
    let mut paths = Vec::with_capacity(weights.len());
    let mut missing_weights: Vec<u16> = Vec::new();

    for &weight in weights {
        let dest = cache_dir.join(format!("{slug}-{weight}.ttf"));
        if dest.exists() {
            paths.push(dest);
        } else {
            missing_weights.push(weight);
        }
    }

    if missing_weights.is_empty() {
        return Ok(paths);
    }

    let url = build_css2_url(family, &missing_weights);
    if remote_font_policy() != RemoteFontPolicy::Allow {
        return Err(RustmotionError::RemoteFontDenied {
            family: family.to_string(),
            weights: missing_weights
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(", "),
            url: url.clone(),
            cache_hint: cache_dir.display().to_string(),
        });
    }
    let css = fetch_css2(&url, family)?;

    let ttf_urls = parse_ttf_urls(&css);
    if ttf_urls.is_empty() {
        return Err(RustmotionError::GoogleFontsNoUrls {
            family: family.to_string(),
        });
    }

    for (i, &weight) in missing_weights.iter().enumerate() {
        let ttf_url = ttf_urls
            .get(i)
            .unwrap_or_else(|| &ttf_urls[ttf_urls.len() - 1]);
        let dest = cache_dir.join(format!("{slug}-{weight}.ttf"));
        fetch_ttf(ttf_url, &dest, family, weight)?;
        paths.push(dest);
    }

    Ok(paths)
}

fn refuse_unsafe_family(family: &str) -> Result<()> {
    let is_family_name = family.chars().any(|c| c.is_ascii_alphanumeric())
        && family
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_'));
    if is_family_name {
        return Ok(());
    }
    Err(RustmotionError::Generic(format!(
        "Google Fonts: '{family}' is not a family name — it names a cache file and a URL, so only \
         letters, digits, spaces, '-' and '_' are accepted"
    )))
}

pub fn build_css2_url(family: &str, weights: &[u16]) -> String {
    let family_encoded = family.replace(' ', "+");
    let weights_str = weights
        .iter()
        .map(|w| w.to_string())
        .collect::<Vec<_>>()
        .join(";");
    format!("https://fonts.googleapis.com/css2?family={family_encoded}:wght@{weights_str}")
}

pub fn parse_ttf_urls(css: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let mut search = css;
    while let Some(start) = search.find("url(") {
        search = &search[start + 4..];
        let inner = search.trim_start_matches(['\'', '"']);
        let end = inner.find([')', '\'', '"']).unwrap_or(inner.len());
        let url = &inner[..end];
        if url.ends_with(".ttf") || url.ends_with(".ttf)") {
            urls.push(url.trim_end_matches(')').to_string());
        }
        if let Some(close) = search.find(')') {
            search = &search[close + 1..];
        } else {
            break;
        }
    }
    urls
}

pub fn family_slug(family: &str) -> String {
    family.to_lowercase().replace(' ', "-")
}

fn fetch_css2(url: &str, family: &str) -> Result<String> {
    let response = ureq::get(url).call().map_err(|e| {
        let cache_hint = font_cache_dir()
            .join(format!("{}-<weight>.ttf", family_slug(family)))
            .display()
            .to_string();
        RustmotionError::GoogleFontsFetch {
            family: family.to_string(),
            url: url.to_string(),
            reason: e.to_string(),
            cache_hint,
        }
    })?;

    response
        .into_body()
        .read_to_string()
        .map_err(|e| RustmotionError::GoogleFontsFetch {
            family: family.to_string(),
            url: url.to_string(),
            reason: e.to_string(),
            cache_hint: font_cache_dir()
                .join(format!("{}-<weight>.ttf", family_slug(family)))
                .display()
                .to_string(),
        })
}

fn fetch_ttf(url: &str, dest: &Path, family: &str, weight: u16) -> Result<()> {
    let response = ureq::get(url)
        .call()
        .map_err(|e| RustmotionError::GoogleFontsTtfFetch {
            family: family.to_string(),
            weight,
            reason: e.to_string(),
        })?;

    let bytes =
        response
            .into_body()
            .read_to_vec()
            .map_err(|e| RustmotionError::GoogleFontsTtfFetch {
                family: family.to_string(),
                weight,
                reason: e.to_string(),
            })?;

    std::fs::write(dest, &bytes).map_err(RustmotionError::Io)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_family_that_leaves_the_cache_directory_or_edits_the_url_is_refused() {
        let root = std::env::temp_dir().join(format!("rm_font_escape_{}", std::process::id()));
        let cache_dir = root.join("fonts");
        std::fs::create_dir_all(&cache_dir).unwrap();
        std::fs::write(root.join("outside-400.ttf"), b"x").unwrap();
        for family in [
            "../outside",
            "a/b",
            "Inter&text=x",
            "Inter#",
            "",
            "..",
            "a\\b",
        ] {
            let err = resolve_google_font(family, &[400], &cache_dir).unwrap_err();
            assert!(
                err.to_string().contains("not a family name"),
                "{family}: {err}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn real_family_names_are_accepted() {
        for family in ["Inter", "Press Start 2P", "M PLUS 1p", "Noto Sans JP"] {
            assert!(refuse_unsafe_family(family).is_ok(), "{family}");
        }
    }

    #[test]
    fn url_single_weight() {
        let url = build_css2_url("Inter", &[400]);
        assert_eq!(
            url,
            "https://fonts.googleapis.com/css2?family=Inter:wght@400"
        );
    }

    #[test]
    fn url_multi_weight() {
        let url = build_css2_url("Inter", &[400, 700]);
        assert_eq!(
            url,
            "https://fonts.googleapis.com/css2?family=Inter:wght@400;700"
        );
    }

    #[test]
    fn url_spaces_become_plus() {
        let url = build_css2_url("JetBrains Mono", &[400]);
        assert_eq!(
            url,
            "https://fonts.googleapis.com/css2?family=JetBrains+Mono:wght@400"
        );
    }

    #[test]
    fn parse_single_ttf_url() {
        let css =
            r#"src: url(https://fonts.gstatic.com/s/inter/v13/foo-400.ttf) format('truetype');"#;
        let urls = parse_ttf_urls(css);
        assert_eq!(
            urls,
            vec!["https://fonts.gstatic.com/s/inter/v13/foo-400.ttf"]
        );
    }

    #[test]
    fn parse_multiple_ttf_urls_from_embedded_css() {
        let css = r#"
@font-face {
  font-family: 'Inter';
  font-style: normal;
  font-weight: 400;
  src: url(https://fonts.gstatic.com/s/inter/v13/UcC73FwrK3iLTeHuS_nVMrMxCp50SjIa1ZL7W0Q5nw.ttf) format('truetype');
}
@font-face {
  font-family: 'Inter';
  font-style: normal;
  font-weight: 700;
  src: url(https://fonts.gstatic.com/s/inter/v13/UcC73FwrK3iLTeHuS_nVMrMxCp50SjIa2ZL7W0Q5nw.ttf) format('truetype');
}
"#;
        let urls = parse_ttf_urls(css);
        assert_eq!(urls.len(), 2);
        assert!(urls[0].ends_with(".ttf"));
        assert!(urls[1].ends_with(".ttf"));
        assert_ne!(urls[0], urls[1]);
    }

    #[test]
    fn parse_css_with_no_ttf_returns_empty() {
        let css = r#"src: url(https://fonts.gstatic.com/foo.woff2) format('woff2');"#;
        let urls = parse_ttf_urls(css);
        assert!(urls.is_empty());
    }

    #[test]
    fn slug_lowercase_spaces_to_hyphens() {
        assert_eq!(family_slug("JetBrains Mono"), "jetbrains-mono");
        assert_eq!(family_slug("Inter"), "inter");
        assert_eq!(family_slug("Noto Sans SC"), "noto-sans-sc");
    }

    fn make_test_cache(test_name: &str) -> PathBuf {
        let base = std::env::temp_dir()
            .join("rustmotion-test-fonts")
            .join(test_name);
        std::fs::create_dir_all(&base).expect("create test cache dir");
        base
    }

    #[test]
    fn cache_hit_returns_path_without_network() {
        let cache_dir = make_test_cache("cache-hit-single");

        let pre_placed = cache_dir.join("inter-400.ttf");
        std::fs::write(&pre_placed, b"fake ttf data").unwrap();

        let paths = resolve_google_font("Inter", &[400], &cache_dir).unwrap();
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0], pre_placed);
    }

    #[test]
    fn cache_hit_multi_weight_all_present() {
        let cache_dir = make_test_cache("cache-hit-multi");

        std::fs::write(cache_dir.join("inter-400.ttf"), b"fake400").unwrap();
        std::fs::write(cache_dir.join("inter-700.ttf"), b"fake700").unwrap();

        let paths = resolve_google_font("Inter", &[400, 700], &cache_dir).unwrap();
        assert_eq!(paths.len(), 2);
    }

    #[test]
    #[ignore = "requires network access"]
    fn live_fetch_inter_400() {
        let cache_dir = make_test_cache("live-inter-400");
        let paths = resolve_google_font("Inter", &[400], &cache_dir).unwrap();
        assert_eq!(paths.len(), 1);
        let size = std::fs::metadata(&paths[0]).unwrap().len();
        assert!(size > 1000, "expected a real TTF, got {size} bytes");
    }

    #[test]
    fn build_css2_url_joins_weights_with_semicolons() {
        assert_eq!(
            build_css2_url("JetBrains Mono", &[400, 700]),
            "https://fonts.googleapis.com/css2?family=JetBrains+Mono:wght@400;700"
        );
    }

    #[test]
    fn parse_ttf_urls_extracts_the_truetype_source() {
        let css =
            r#"src: url(https://fonts.gstatic.com/s/inter/v13/foo-400.ttf) format('truetype');"#;
        assert_eq!(
            parse_ttf_urls(css),
            vec!["https://fonts.gstatic.com/s/inter/v13/foo-400.ttf"]
        );
    }

    #[test]
    fn family_slug_lowercases_and_hyphenates() {
        assert_eq!(family_slug("JetBrains Mono"), "jetbrains-mono");
        assert_eq!(family_slug("Inter"), "inter");
    }
}

#[cfg(test)]
mod remote_font_policy_tests {
    use super::*;

    struct Restore(RemoteFontPolicy);
    impl Drop for Restore {
        fn drop(&mut self) {
            set_remote_font_policy(self.0);
        }
    }

    fn a_cache_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rm_font_policy_{}_{}_{name}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("cache dir");
        dir
    }

    #[test]
    fn the_default_is_deny() {
        assert_eq!(
            RemoteFontPolicy::default(),
            RemoteFontPolicy::Deny,
            "a scenario is untrusted input and it chooses the target of the request"
        );
    }

    #[test]
    fn a_family_that_is_not_cached_is_refused_by_name_without_touching_the_network() {
        let _restore = Restore(remote_font_policy());
        set_remote_font_policy(RemoteFontPolicy::Deny);
        let dir = a_cache_dir("denied");

        let err = resolve_google_font("Zilla Slab Highlight", &[700], &dir)
            .expect_err("a missing weight would have to be fetched");
        let message = err.to_string();
        assert!(
            message.contains("Zilla Slab Highlight") && message.contains("700"),
            "the refusal has to name the family and the weights: {message}"
        );
        assert!(
            message.contains("fonts.googleapis.com"),
            "and the target it declined to reach: {message}"
        );
        assert!(
            message.contains("--allow-remote-fonts"),
            "and the one flag that opts in: {message}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_family_already_in_the_cache_needs_no_flag() {
        let _restore = Restore(remote_font_policy());
        set_remote_font_policy(RemoteFontPolicy::Deny);
        let dir = a_cache_dir("cached");
        let slug = family_slug("Zilla Slab Highlight");
        std::fs::write(dir.join(format!("{slug}-700.ttf")), b"not a real face").expect("seed");

        let paths = resolve_google_font("Zilla Slab Highlight", &[700], &dir)
            .expect("nothing has to be fetched, so nothing is denied");
        assert_eq!(
            paths.len(),
            1,
            "denying the network must not break an offline render that already has its fonts"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn only_the_weights_that_are_missing_are_named_in_the_refusal() {
        let _restore = Restore(remote_font_policy());
        set_remote_font_policy(RemoteFontPolicy::Deny);
        let dir = a_cache_dir("partial");
        let slug = family_slug("Inter");
        std::fs::write(dir.join(format!("{slug}-400.ttf")), b"not a real face").expect("seed");

        let message = resolve_google_font("Inter", &[400, 700], &dir)
            .expect_err("700 is missing")
            .to_string();
        assert!(
            message.contains("700") && !message.contains("400, 700"),
            "400 is already on disk and needs no request, so it has no business in the \
             refusal: {message}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
