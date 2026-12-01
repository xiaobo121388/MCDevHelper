use super::install::{digest, version};
use reqwest::{Client, RequestBuilder, Url};
use serde::Serialize;
use serde_json::Value;
use std::{path::PathBuf, time::Duration};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

const PORTAL: &str = "https://mcdev.webapp.163.com/";
const TOKEN: &str = "https://mc-launcher.webapp.163.com/users/refresh_mcs_user_token";
const DISCOVERY: &str = "https://x19.update.netease.com/serverlist/experience.0.4.json";
const QUERY: &str = "/interconn/web/pack-setting/get-for-mcstudio";
const LOGIN: &str = "MODPC_LOGIN_REQUIRED";
pub(crate) const LOGIN_VIEW: &str = "modpc-netease-login";

#[derive(Clone, Serialize)]
pub(crate) struct Release {
    pub channel: &'static str,
    pub version: String,
    #[serde(skip)]
    pub patch: Url,
    #[serde(skip)]
    pub md5: Option<String>,
}
impl Release {
    pub fn direct(v: &str) -> Result<Self, String> {
        if !version(v) {
            return Err("请输入完整的四段游戏版本号".into());
        }
        let mut parts = v.split('.');
        let family = format!("{}.{}", parts.next().unwrap(), parts.next().unwrap());
        let url = format!(
            "https://g79.gdl.netease.com/Win64.Netease.Haldra.Release.netease_mcs_{family}.{v}_full_patch/patch.json"
        );
        let md5 = match v {
            "3.10.0.467018" => Some("e434593f23df2b321721ee039f5026a9"),
            "3.9.0.401155" => Some("02366154f72ef6a6553dc0576059a423"),
            _ => None,
        };
        Ok(Self {
            channel: "direct",
            version: v.into(),
            patch: Url::parse(&url).map_err(|_| "版本地址无效")?,
            md5: md5.map(String::from),
        })
    }
    pub fn zip(&self) -> Result<Url, String> {
        let mut result = self.patch.clone();
        let path = self
            .patch
            .path()
            .strip_suffix("/patch.json")
            .ok_or("补丁地址无效")?;
        result.set_path(&format!("{path}.zip"));
        Ok(result)
    }
}

fn official_url(url: &Url, suffix: &str) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.fragment().is_none()
        && url.host_str().is_some_and(|h| h.ends_with(suffix))
}
fn releases(json: &Value) -> Result<Vec<Release>, String> {
    let entries = json["entities"]
        .as_object()
        .ok_or("版本清单缺少 entities")?;
    let mut result = Vec::new();
    for channel in [
        "stable_x64",
        "beta_x64",
        "stable_haldra_x64",
        "beta_haldra_x64",
    ] {
        let Some(v) = json[channel].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let bad = || format!("官方渠道 {channel} 指向无效的版本或下载清单");
        let row = entries.get(v).ok_or_else(bad)?;
        let mut patch = row["url"]
            .as_str()
            .and_then(|s| Url::parse(s).ok())
            .ok_or_else(bad)?;
        if patch.scheme() == "http" {
            patch.set_scheme("https").map_err(|_| bad())?;
        }
        let md5 = row["md5"].as_str().filter(|h| digest(h)).ok_or_else(bad)?;
        if !version(v)
            || !official_url(&patch, ".gdl.netease.com")
            || !patch.path().ends_with("/patch.json")
        {
            return Err(bad());
        }
        result.push(Release {
            channel,
            version: v.into(),
            patch,
            md5: Some(md5.into()),
        });
    }
    if result.is_empty() {
        return Err("官方清单没有发布 x64 稳定版或 Beta".into());
    }
    Ok(result)
}

fn login_view(app: &AppHandle) -> Result<WebviewWindow, String> {
    let name = LOGIN_VIEW;
    let view = if let Some(view) = app.get_webview_window(name) {
        view
    } else {
        let profile: PathBuf = app
            .state::<crate::AppState>()
            .index
            .path()
            .parent()
            .ok_or("无法定位 MCDH 登录目录")?
            .join("modpc-login");
        WebviewWindowBuilder::new(app, name, WebviewUrl::External(PORTAL.parse().unwrap()))
            .title("网易开发者登录 · ModPC")
            .data_directory(profile)
            .inner_size(960., 720.)
            .on_navigation(|u| {
                u.as_str() == "about:blank"
                    || (u.scheme() == "https"
                        && u.host_str().is_some_and(|h| {
                            [".163.com", ".netease.com", ".126.net"]
                                .iter()
                                .any(|s| h.ends_with(s))
                        }))
            })
            .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
            .build()
            .map_err(|e| format!("无法打开网易登录窗口：{e}"))?
    };
    view.show()
        .and_then(|_| view.set_focus())
        .map_err(|e| e.to_string())?;
    Ok(view)
}

#[tauri::command]
pub(crate) async fn modpc_login(app: AppHandle) -> Result<(), String> {
    login_view(&app).map(|_| ())
}

pub(super) fn client() -> Result<Client, String> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(45))
        .build()
        .map_err(|_| "无法初始化 HTTPS".into())
}

pub(super) async fn response(req: RequestBuilder) -> Result<reqwest::Response, String> {
    let r = req
        .send()
        .await
        .map_err(|_| "连接网易服务失败或超时，请检查网络后重试")?;
    if !r.status().is_success() {
        return Err(format!("网易服务返回 HTTP {}", r.status().as_u16()));
    }
    Ok(r)
}
pub(super) async fn bytes(req: RequestBuilder, max: usize) -> Result<Vec<u8>, String> {
    let mut r = response(req.timeout(Duration::from_secs(60))).await?;
    if r.content_length().is_some_and(|n| n > max as u64) {
        return Err("网易响应大小超限".into());
    }
    let mut out = Vec::new();
    while let Some(chunk) = r.chunk().await.map_err(|_| "读取网易响应失败")? {
        if out.len() + chunk.len() > max {
            return Err("网易响应大小超限".into());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}
async fn json(req: RequestBuilder, max: usize) -> Result<Value, String> {
    serde_json::from_slice(&bytes(req, max).await?).map_err(|_| "网易返回的不是有效 JSON".into())
}

pub(super) async fn query(app: &AppHandle) -> Result<Vec<Release>, String> {
    let c = client()?;
    let discovery = json(c.get(DISCOVERY), 256 * 1024).await?;
    let url = discovery["WebServerUrl"]
        .as_str()
        .and_then(|v| Url::parse(v).ok())
        .filter(|u| official_url(u, ".nie.netease.com"))
        .and_then(|u| u.join(QUERY).ok())
        .ok_or("网易服务发现返回了无效的 WebServerUrl")?;
    let request = || {
        c.post(url.clone())
            .json(&serde_json::json!({"setting_name":"sdkclient_full_patchlist"}))
    };
    let guest = json(request(), 16 << 20).await?;
    if !matches!(guest["code"].as_i64(), Some(10 | 22)) {
        return parse_response(&guest);
    }
    let view = app.get_webview_window(LOGIN_VIEW).ok_or(LOGIN)?;
    // Only browser cookies scoped to the exact official token endpoint, from MCDH's own login profile.
    let cookies = tokio::time::timeout(
        Duration::from_secs(12),
        tauri::async_runtime::spawn_blocking(move || view.cookies_for_url(TOKEN.parse().unwrap())),
    )
    .await
    .map_err(|_| "登录窗口无响应，请重新打开 MCDH 后再查官方渠道")?
    .map_err(|_| LOGIN)?
    .map_err(|_| LOGIN)?;
    if cookies.is_empty() {
        return Err(LOGIN.into());
    }
    let cookie = cookies
        .iter()
        .map(|c| format!("{}={}", c.name(), c.value()))
        .collect::<Vec<_>>()
        .join("; ");
    let mut token = c
        .post(TOKEN)
        .header("Origin", PORTAL.trim_end_matches('/'))
        .header("Referer", PORTAL)
        .header("Cookie", cookie)
        .json(&serde_json::json!({}));
    if let Some(code) = cookies.iter().find(|c| c.name() == "oversea_authcode") {
        token = token.header("ACCOUNT-TOKEN", code.value());
    }
    let auth = json(token, 128 * 1024).await?;
    let id = auth["data"]["user_id"]
        .as_u64()
        .or_else(|| auth["data"]["user_id"].as_str()?.parse().ok())
        .filter(|id| *id > 0)
        .ok_or(LOGIN)?;
    let token = auth["data"]["token"]
        .as_str()
        .filter(|t| !t.is_empty() && auth["status"] == "ok")
        .ok_or(LOGIN)?;
    let catalog = json(
        request()
            .header("user-id", id.to_string())
            .header("user-token", token),
        16 << 20,
    )
    .await?;
    parse_response(&catalog)
}

fn parse_response(catalog: &Value) -> Result<Vec<Release>, String> {
    match catalog["code"].as_i64() {
        Some(0) => (),
        Some(10 | 22) => return Err(LOGIN.into()),
        _ => return Err("网易未返回 ModPC 版本清单".into()),
    }
    let data = serde_json::from_str(
        catalog["entity"]["setting_value"]
            .as_str()
            .ok_or("缺少版本清单")?,
    )
    .map_err(|_| "版本清单格式无效")?;
    releases(&data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_download_is_an_official_url_and_never_a_channel_claim() {
        assert!(Release::direct("../3.10.0.1").is_err());
        let v = Release::direct("3.9.0.401155").unwrap();
        assert_eq!(v.channel, "direct");
        assert_eq!(v.md5.as_deref(), Some("02366154f72ef6a6553dc0576059a423"));
        assert_eq!(
            v.zip().unwrap().as_str(),
            "https://g79.gdl.netease.com/Win64.Netease.Haldra.Release.netease_mcs_3.9.3.9.0.401155_full_patch.zip"
        );
    }
    #[test]
    fn pointers_not_max_or_preview() {
        let item = serde_json::json!({"url":"https://g79.gdl.netease.com/pkg/patch.json","md5":"a".repeat(32)});
        let mut data = serde_json::json!({"stable_x64":"3.8.0.1","beta_haldra_x64":"3.10.0.2","stable_new_x64":"3.11.0.1","entities":{"3.8.0.1":item,"3.10.0.2":item,"3.11.0.1":item}});
        let rows = releases(&data).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].version, "3.8.0.1");
        assert_eq!(rows[1].channel, "beta_haldra_x64");
        assert_eq!(rows[1].zip().unwrap().path(), "/pkg.zip");
        data["entities"]["3.8.0.1"]["url"] = "https://example.org/pkg/patch.json".into();
        assert!(releases(&data).is_err());
    }
}
