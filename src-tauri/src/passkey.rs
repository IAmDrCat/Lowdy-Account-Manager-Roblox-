//! Windows passkeys (WebAuthn) for Roblox accounts.
//!
//! Lowdy asks Roblox for a passkey challenge, hands it to the passkey manager
//! built into Windows (Windows Hello), and sends the signed answer back. The
//! private key never leaves Windows, and Lowdy only keeps the passkey's public
//! id so it can ask for the right one next time.

use crate::error::{fail, AppError, Res};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Value};

const ORIGIN: &str = "https://www.roblox.com";

/// The kinds of key Windows can be relied on to sign with: ES256 and RS256.
/// Windows Hello also agrees to make others, such as ES384, but some PCs'
/// security chips then refuse to use them, and every sign-in ends in "There was
/// a problem signing in with your passkey".
const ALGORITHMS: [i32; 2] = [-7, -257];

/// Makes a Roblox page ask for the same kinds of key, in every Lowdy window.
pub const ALGORITHMS_JS: &str = r#"(function(){
  var c=navigator.credentials; if(!c) return;
  var create=c.create.bind(c);
  c.create=function(o){
    var p=o&&o.publicKey&&o.publicKey.pubKeyCredParams;
    if(p&&p.length){
      var ok=[-7,-257].map(function(a){return Array.prototype.find.call(p,function(x){return x.alg===a})}).filter(Boolean);
      if(ok.length) o=Object.assign({},o,{publicKey:Object.assign({},o.publicKey,{pubKeyCredParams:ok})});
    }
    return create(o);
  };
})();"#;

/// Makes a Roblox window offer only the passkey manager built into Windows,
/// instead of phones and security keys. Used when Roblox wants the person to
/// confirm something first, so the passkey has to be made on its own page.
/// `old` is the saved passkey the new one may replace.
pub fn windows_only_js(old: Option<&str>) -> String {
    let old = old.and_then(|k| unb64(k).ok()).map(|k| b64(&k)).unwrap_or_default();
    WINDOWS_ONLY_JS.replace("OLD_ID", &old)
}

const WINDOWS_ONLY_JS: &str = r#"(function(){
  var c=navigator.credentials; if(!c) return;
  var create=c.create.bind(c), get=c.get.bind(c), old='OLD_ID';
  var id=function(b){
    var u=b.buffer?new Uint8Array(b.buffer,b.byteOffset,b.byteLength):new Uint8Array(b);
    return btoa(String.fromCharCode.apply(null,u)).replace(/\+/g,'-').replace(/\//g,'_').replace(/=+$/,'');
  };
  c.create=function(o){
    if(o&&o.publicKey){
      var k=o.publicKey, s=Object.assign({},k.authenticatorSelection,{authenticatorAttachment:'platform',residentKey:'required',requireResidentKey:true});
      var n=Object.assign({},k,{authenticatorSelection:s,hints:['client-device']});
      if(old&&k.excludeCredentials) n.excludeCredentials=Array.prototype.filter.call(k.excludeCredentials,function(x){return id(x.id)!==old});
      o=Object.assign({},o,{publicKey:n});
    }
    return create(o);
  };
  c.get=function(o){
    if(o&&o.publicKey) o=Object.assign({},o,{publicKey:Object.assign({},o.publicKey,{hints:['client-device']})});
    return get(o);
  };
})();"#;

pub fn b64(data: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(data)
}

/// Decode base64 in either alphabet, padded or not.
pub fn unb64(s: &str) -> Res<Vec<u8>> {
    let s = s.trim().trim_end_matches('=').replace('+', "-").replace('/', "_");
    URL_SAFE_NO_PAD.decode(s).map_err(|_| AppError::Msg("Roblox sent a passkey request Lowdy couldn't read.".into()))
}

/// What Roblox wants a new passkey to look like.
#[derive(Debug, PartialEq)]
pub struct CreateRequest {
    pub rp_id: String,
    pub rp_name: String,
    pub user_id: Vec<u8>,
    pub user_name: String,
    pub user_display_name: String,
    pub challenge: String,
    pub algorithms: Vec<i32>,
    pub exclude: Vec<Vec<u8>>,
    pub attestation: String,
}

#[derive(Debug, PartialEq)]
pub struct SignRequest {
    pub rp_id: String,
    pub challenge: String,
    pub allow: Vec<Vec<u8>>,
}

/// A passkey Windows just made.
pub struct Created {
    pub id: Vec<u8>,
    pub attestation_object: Vec<u8>,
}

/// A challenge signed by an existing passkey.
pub struct Signed {
    pub id: Vec<u8>,
    pub authenticator_data: Vec<u8>,
    pub signature: Vec<u8>,
    pub user_id: Vec<u8>,
}

fn options(raw: &str) -> Res<Value> {
    let v: Value = serde_json::from_str(raw)?;
    Ok(if v["publicKey"].is_object() { v["publicKey"].clone() } else { v })
}

fn challenge(o: &Value) -> Res<String> {
    let c = unb64(o["challenge"].as_str().unwrap_or(""))?;
    if c.is_empty() {
        return fail("Roblox sent a passkey request without a challenge.");
    }
    Ok(b64(&c))
}

fn roblox_rp(id: Option<&str>) -> Res<String> {
    let id = id.unwrap_or("roblox.com");
    if id == "roblox.com" || id == "www.roblox.com" {
        return Ok(id.to_string());
    }
    fail("That passkey request isn't for roblox.com, so Lowdy stopped.")
}

fn ids(list: &Value) -> Res<Vec<Vec<u8>>> {
    list.as_array().into_iter().flatten().filter_map(|c| c["id"].as_str()).map(unb64).collect()
}

pub fn parse_create(raw: &str) -> Res<CreateRequest> {
    let o = options(raw)?;
    let user_name = o["user"]["name"].as_str().unwrap_or("Roblox").to_string();
    let offered: Vec<i64> = o["pubKeyCredParams"].as_array().into_iter().flatten().filter_map(|p| p["alg"].as_i64()).collect();
    // No list at all means the WebAuthn defaults, which are these two.
    let algorithms: Vec<i32> = ALGORITHMS.into_iter().filter(|a| offered.is_empty() || offered.contains(&i64::from(*a))).collect();
    if algorithms.is_empty() {
        return fail("Roblox asked for a kind of passkey Windows can't reliably use.");
    }
    let user_id = unb64(o["user"]["id"].as_str().unwrap_or(""))?;
    if user_id.is_empty() {
        return fail("Roblox sent a passkey request without a user.");
    }
    Ok(CreateRequest {
        rp_id: roblox_rp(o["rp"]["id"].as_str())?,
        rp_name: o["rp"]["name"].as_str().unwrap_or("Roblox").to_string(),
        user_id,
        user_display_name: o["user"]["displayName"].as_str().filter(|n| !n.is_empty()).unwrap_or(&user_name).to_string(),
        user_name,
        challenge: challenge(&o)?,
        algorithms,
        exclude: ids(&o["excludeCredentials"])?,
        attestation: o["attestation"].as_str().unwrap_or("none").to_string(),
    })
}

pub fn parse_sign(raw: &str) -> Res<SignRequest> {
    let o = options(raw)?;
    Ok(SignRequest { rp_id: roblox_rp(o["rpId"].as_str())?, challenge: challenge(&o)?, allow: ids(&o["allowCredentials"])? })
}

/// The exact bytes that get signed, in the order the WebAuthn spec sets.
pub fn client_data(kind: &str, challenge: &str) -> String {
    format!(r#"{{"type":"{kind}","challenge":"{challenge}","origin":"{ORIGIN}","crossOrigin":false}}"#)
}

pub fn create_response(c: &Created, client_data: &str) -> String {
    json!({
        "id": b64(&c.id),
        "rawId": b64(&c.id),
        "type": "public-key",
        "authenticatorAttachment": "platform",
        "clientExtensionResults": {},
        "response": {
            "attestationObject": b64(&c.attestation_object),
            "clientDataJSON": b64(client_data.as_bytes()),
            "transports": ["internal"],
        },
    })
    .to_string()
}

pub fn sign_response(s: &Signed, client_data: &str) -> String {
    let mut response = json!({
        "authenticatorData": b64(&s.authenticator_data),
        "clientDataJSON": b64(client_data.as_bytes()),
        "signature": b64(&s.signature),
    });
    if !s.user_id.is_empty() {
        response["userHandle"] = b64(&s.user_id).into();
    }
    json!({
        "id": b64(&s.id),
        "rawId": b64(&s.id),
        "type": "public-key",
        "authenticatorAttachment": "platform",
        "clientExtensionResults": {},
        "response": response,
    })
    .to_string()
}

#[cfg(any(windows, feature = "wincheck"))]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use std::mem::{transmute, zeroed};
    use std::ptr::null_mut;
    use std::sync::OnceLock;
    use windows_sys::core::HRESULT;
    use windows_sys::Win32::Foundation::{BOOL, HWND};
    use windows_sys::Win32::Networking::WindowsWebServices::*;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

    const TIMEOUT_MS: u32 = 120_000;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    type MakeFn = unsafe extern "system" fn(
        HWND,
        *const WEBAUTHN_RP_ENTITY_INFORMATION,
        *const WEBAUTHN_USER_ENTITY_INFORMATION,
        *const WEBAUTHN_COSE_CREDENTIAL_PARAMETERS,
        *const WEBAUTHN_CLIENT_DATA,
        *const WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS,
        *mut *mut WEBAUTHN_CREDENTIAL_ATTESTATION,
    ) -> HRESULT;
    type GetFn = unsafe extern "system" fn(
        HWND,
        *const u16,
        *const WEBAUTHN_CLIENT_DATA,
        *const WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS,
        *mut *mut WEBAUTHN_ASSERTION,
    ) -> HRESULT;
    type DeleteFn = unsafe extern "system" fn(u32, *const u8) -> HRESULT;

    /// Loaded by hand rather than linked: older Windows 10 builds don't have
    /// webauthn.dll, and linking to it would stop Lowdy from starting there.
    struct Api {
        make: MakeFn,
        free_made: unsafe extern "system" fn(*const WEBAUTHN_CREDENTIAL_ATTESTATION),
        get: GetFn,
        free_got: unsafe extern "system" fn(*const WEBAUTHN_ASSERTION),
        hello_ready: unsafe extern "system" fn(*mut BOOL) -> HRESULT,
        /// Windows 11 22H2 and later.
        delete: Option<DeleteFn>,
    }

    fn api() -> Res<&'static Api> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        API.get_or_init(|| unsafe {
            let dll = LoadLibraryExW(wide("webauthn.dll").as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if dll.is_null() {
                return None;
            }
            let f = |name: &[u8]| GetProcAddress(dll, name.as_ptr());
            // SAFETY: each type matches the function's signature in webauthn.h.
            Some(Api {
                make: transmute::<_, MakeFn>(f(b"WebAuthNAuthenticatorMakeCredential\0")?),
                free_made: transmute::<_, unsafe extern "system" fn(*const WEBAUTHN_CREDENTIAL_ATTESTATION)>(f(b"WebAuthNFreeCredentialAttestation\0")?),
                get: transmute::<_, GetFn>(f(b"WebAuthNAuthenticatorGetAssertion\0")?),
                free_got: transmute::<_, unsafe extern "system" fn(*const WEBAUTHN_ASSERTION)>(f(b"WebAuthNFreeAssertion\0")?),
                hello_ready: transmute::<_, unsafe extern "system" fn(*mut BOOL) -> HRESULT>(f(b"WebAuthNIsUserVerifyingPlatformAuthenticatorAvailable\0")?),
                delete: f(b"WebAuthNDeletePlatformCredential\0").map(|p| transmute::<_, DeleteFn>(p)),
            })
        })
        .as_ref()
        .ok_or_else(|| AppError::Msg("This version of Windows doesn't support passkeys. Update Windows and try again.".into()))
    }

    /// The API, once Windows Hello is known to be set up.
    fn ready() -> Res<&'static Api> {
        let api = api()?;
        let mut ok: BOOL = 0;
        if unsafe { (api.hello_ready)(&mut ok) } < 0 || ok == 0 {
            return fail("Windows Hello isn't set up on this PC. Add a PIN in Windows Settings > Accounts > Sign-in options, then try again.");
        }
        Ok(api)
    }

    fn check(hr: HRESULT) -> Res<()> {
        if hr >= 0 {
            return Ok(());
        }
        fail(match hr as u32 {
            0x8009_0036 | 0x8007_04C7 => "Windows passkey cancelled.".to_string(),
            0x8009_000F => "This PC already has a passkey for this account. If it doesn't work, delete it in Windows Settings > Accounts > Passkeys, then save a new one.".to_string(),
            0x8009_0011 => "No matching Roblox passkey was found on this PC.".to_string(),
            0x8007_05B4 => "The Windows passkey prompt timed out. Try again.".to_string(),
            code => format!("Windows couldn't use a passkey (error 0x{code:08X})."),
        })
    }

    unsafe fn copy(p: *const u8, len: u32) -> Vec<u8> {
        if p.is_null() || len == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(p, len as usize).to_vec()
        }
    }

    fn client(json: &str) -> WEBAUTHN_CLIENT_DATA {
        WEBAUTHN_CLIENT_DATA {
            dwVersion: WEBAUTHN_CLIENT_DATA_CURRENT_VERSION,
            cbClientDataJSON: json.len() as u32,
            pbClientDataJSON: json.as_ptr() as *mut u8,
            pwszHashAlgId: WEBAUTHN_HASH_ALGORITHM_SHA_256,
        }
    }

    /// Owns the nested pointers Windows expects for a list of passkey ids.
    /// The heap buffers stay put when this moves, so the pointers stay valid.
    struct CredList {
        _items: Vec<WEBAUTHN_CREDENTIAL_EX>,
        _ptrs: Vec<*mut WEBAUTHN_CREDENTIAL_EX>,
        list: WEBAUTHN_CREDENTIAL_LIST,
    }

    fn cred_list(ids: &[Vec<u8>]) -> CredList {
        let mut items: Vec<_> = ids
            .iter()
            .map(|id| WEBAUTHN_CREDENTIAL_EX {
                dwVersion: WEBAUTHN_CREDENTIAL_EX_CURRENT_VERSION,
                cbId: id.len() as u32,
                pbId: id.as_ptr() as *mut u8,
                pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
                dwTransports: 0,
            })
            .collect();
        let base = items.as_mut_ptr();
        let mut ptrs: Vec<_> = (0..items.len()).map(|i| unsafe { base.add(i) }).collect();
        let list = WEBAUTHN_CREDENTIAL_LIST { cCredentials: ptrs.len() as u32, ppCredentials: ptrs.as_mut_ptr() };
        CredList { _items: items, _ptrs: ptrs, list }
    }

    pub fn create(hwnd: isize, r: &CreateRequest, client_json: &str) -> Res<Created> {
        let api = ready()?;
        let (rp_id, rp_name) = (wide(&r.rp_id), wide(&r.rp_name));
        let (name, display) = (wide(&r.user_name), wide(&r.user_display_name));
        let rp = WEBAUTHN_RP_ENTITY_INFORMATION {
            dwVersion: WEBAUTHN_RP_ENTITY_INFORMATION_CURRENT_VERSION,
            pwszId: rp_id.as_ptr(),
            pwszName: rp_name.as_ptr(),
            pwszIcon: std::ptr::null(),
        };
        let user = WEBAUTHN_USER_ENTITY_INFORMATION {
            dwVersion: WEBAUTHN_USER_ENTITY_INFORMATION_CURRENT_VERSION,
            cbId: r.user_id.len() as u32,
            pbId: r.user_id.as_ptr() as *mut u8,
            pwszName: name.as_ptr(),
            pwszIcon: std::ptr::null(),
            pwszDisplayName: display.as_ptr(),
        };
        let mut algs: Vec<_> = r
            .algorithms
            .iter()
            .map(|a| WEBAUTHN_COSE_CREDENTIAL_PARAMETER {
                dwVersion: WEBAUTHN_COSE_CREDENTIAL_PARAMETER_CURRENT_VERSION,
                pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
                lAlg: *a,
            })
            .collect();
        let params = WEBAUTHN_COSE_CREDENTIAL_PARAMETERS { cCredentialParameters: algs.len() as u32, pCredentialParameters: algs.as_mut_ptr() };
        let data = client(client_json);
        let mut exclude = cred_list(&r.exclude);

        // Version 3 is the oldest layout with an exclude list, and every
        // Windows that has webauthn.dll accepts it.
        let mut opts: WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS = unsafe { zeroed() };
        opts.dwVersion = WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_3;
        opts.dwTimeoutMilliseconds = TIMEOUT_MS;
        opts.dwAuthenticatorAttachment = WEBAUTHN_AUTHENTICATOR_ATTACHMENT_PLATFORM;
        opts.bRequireResidentKey = 1; // so it can sign in without a username
        opts.dwUserVerificationRequirement = WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED;
        opts.dwAttestationConveyancePreference = match r.attestation.as_str() {
            "direct" | "enterprise" => WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_DIRECT,
            "indirect" => WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_INDIRECT,
            _ => WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_NONE,
        };
        if !r.exclude.is_empty() {
            opts.pExcludeCredentialList = &mut exclude.list;
        }

        let mut out = null_mut();
        unsafe {
            check((api.make)(hwnd as *mut c_void, &rp, &user, &params, &data, &opts, &mut out))?;
            if out.is_null() {
                return fail("Windows didn't return the new passkey.");
            }
            let a = &*out;
            let made = Created {
                id: copy(a.pbCredentialId, a.cbCredentialId),
                attestation_object: copy(a.pbAttestationObject, a.cbAttestationObject),
            };
            (api.free_made)(out);
            Ok(made)
        }
    }

    pub fn sign(hwnd: isize, r: &SignRequest, client_json: &str) -> Res<Signed> {
        let api = ready()?;
        let rp_id = wide(&r.rp_id);
        let data = client(client_json);
        let mut allow = cred_list(&r.allow);

        let mut opts: WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS = unsafe { zeroed() };
        opts.dwVersion = WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_4;
        opts.dwTimeoutMilliseconds = TIMEOUT_MS;
        opts.dwAuthenticatorAttachment = WEBAUTHN_AUTHENTICATOR_ATTACHMENT_PLATFORM;
        opts.dwUserVerificationRequirement = WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED;
        if !r.allow.is_empty() {
            opts.pAllowCredentialList = &mut allow.list;
        }

        let mut out = null_mut();
        unsafe {
            let hr = (api.get)(hwnd as *mut c_void, rp_id.as_ptr(), &data, &opts, &mut out);
            // Windows reports closing its own error message as a cancel too.
            if hr as u32 == 0x8009_0036 || hr as u32 == 0x8007_04C7 {
                return fail("Windows passkey sign-in stopped. If Windows said something went wrong, that passkey can't be used on this PC. Log in another way, then save a new one.");
            }
            check(hr)?;
            if out.is_null() {
                return fail("Windows didn't return a passkey sign-in.");
            }
            let a = &*out;
            let signed = Signed {
                id: copy(a.Credential.pbId, a.Credential.cbId),
                authenticator_data: copy(a.pbAuthenticatorData, a.cbAuthenticatorData),
                signature: copy(a.pbSignature, a.cbSignature),
                user_id: copy(a.pbUserId, a.cbUserId),
            };
            (api.free_got)(out);
            Ok(signed)
        }
    }

    /// Take back a passkey Roblox didn't accept, so Windows doesn't keep a dead
    /// one. Returns false where Windows can't do that (before Windows 11 22H2).
    pub fn delete(id: &[u8]) -> bool {
        match api() {
            Ok(Api { delete: Some(del), .. }) => unsafe { del(id.len() as u32, id.as_ptr()) >= 0 },
            _ => false,
        }
    }
}

#[cfg(not(any(windows, feature = "wincheck")))]
mod imp {
    use super::*;

    pub fn create(_: isize, _: &CreateRequest, _: &str) -> Res<Created> {
        fail("Windows passkeys only work on Windows.")
    }
    pub fn sign(_: isize, _: &SignRequest, _: &str) -> Res<Signed> {
        fail("Windows passkeys only work on Windows.")
    }
    pub fn delete(_: &[u8]) -> bool {
        false
    }
}

pub use imp::{create, delete, sign};

#[cfg(test)]
mod tests {
    use super::*;

    const CREATE: &str = r#"{"publicKey":{"rp":{"id":"roblox.com","name":"Roblox"},"user":{"id":"MTIz","name":"nova","displayName":""},
        "challenge":"-_8=","pubKeyCredParams":[{"type":"public-key","alg":-7}],"excludeCredentials":[{"type":"public-key","id":"AQI"}]}}"#;

    #[test]
    fn reads_create_options() {
        let r = parse_create(CREATE).unwrap();
        assert_eq!(r.user_id, b"123");
        assert_eq!(r.user_display_name, "nova");
        assert_eq!(r.challenge, "-_8");
        assert_eq!(r.algorithms, vec![-7]);
        assert_eq!(r.exclude, vec![vec![1, 2]]);
        assert_eq!(r.attestation, "none");
    }

    #[test]
    fn asks_only_for_keys_windows_can_sign_with() {
        let list = |l: &str| parse_create(&CREATE.replace(r#"[{"type":"public-key","alg":-7}]"#, l)).map(|r| r.algorithms);
        assert_eq!(list(r#"[{"alg":-35},{"alg":-8},{"alg":-257},{"alg":-7}]"#).unwrap(), vec![-7, -257]);
        assert_eq!(list("[]").unwrap(), vec![-7, -257]);
        assert!(list(r#"[{"alg":-35}]"#).is_err());
    }

    #[test]
    fn only_a_real_id_goes_into_the_page_script() {
        assert!(windows_only_js(Some("AQI=")).contains("old='AQI'"));
        assert!(windows_only_js(Some("';alert(1)//")).contains("old=''"));
        assert!(windows_only_js(None).contains("old=''"));
    }

    #[test]
    fn reads_sign_options_with_or_without_wrapper() {
        let flat = parse_sign(r#"{"challenge":"+/8","rpId":"roblox.com"}"#).unwrap();
        let wrapped = parse_sign(r#"{"publicKey":{"challenge":"-_8","rpId":"roblox.com"}}"#).unwrap();
        assert_eq!(flat, wrapped);
        assert!(flat.allow.is_empty());
    }

    #[test]
    fn refuses_other_sites_and_missing_challenges() {
        assert!(parse_sign(r#"{"challenge":"AQI","rpId":"evil-roblox.com"}"#).is_err());
        assert!(parse_create(&CREATE.replace(r#""id":"roblox.com""#, r#""id":"example.com""#)).is_err());
        assert!(parse_sign(r#"{"rpId":"roblox.com"}"#).is_err());
        assert!(parse_sign("not json").is_err());
    }

    #[test]
    fn client_data_is_what_roblox_checks() {
        let v: Value = serde_json::from_str(&client_data("webauthn.get", "-_8")).unwrap();
        assert_eq!(v["type"], "webauthn.get");
        assert_eq!(v["challenge"], "-_8");
        assert_eq!(v["origin"], "https://www.roblox.com");
    }

    #[test]
    fn sign_response_leaves_out_an_empty_user() {
        let mut s = Signed { id: vec![1, 2], authenticator_data: vec![3], signature: vec![4], user_id: vec![] };
        let v: Value = serde_json::from_str(&sign_response(&s, "{}")).unwrap();
        assert_eq!(v["rawId"], "AQI");
        assert!(v["response"].get("userHandle").is_none());
        s.user_id = b"123".to_vec();
        let v: Value = serde_json::from_str(&sign_response(&s, "{}")).unwrap();
        assert_eq!(v["response"]["userHandle"], "MTIz");
    }
}
