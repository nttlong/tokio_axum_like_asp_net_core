use crate::error::AppError;
use crate::privilege::{EndpointMetadata, GrantedPrivileges, PrivilegeRequirement};
use crate::problem::ProblemDetails;
use crate::security::AuthenticatedIdentity;
use axum::body::Body;
use axum::extract::{ConnectInfo, FromRequestParts};
use bytes::Bytes;
use http::request::Parts;
use http::{
    Extensions, HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, Version, header,
};
use http_body_util::{BodyExt, LengthLimitError, Limited};
use std::any::Any;
use std::collections::HashMap;
use std::fmt;
use std::hash::{BuildHasher, RandomState};
use std::marker::PhantomData;
use std::net::{IpAddr, SocketAddr};
use std::ops::Deref;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock, Weak};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::Notify;

pub const REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");
pub const DEFAULT_BODY_LIMIT: usize = 2 * 1024 * 1024;
const MAX_REQUEST_ID_LEN: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BodyMode {
    #[default]
    Buffered,
    Streaming,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    kind: String,
    value: String,
}

impl Claim {
    pub fn new(kind: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            value: value.into(),
        }
    }

    pub fn kind(&self) -> &str {
        &self.kind
    }

    pub fn value(&self) -> &str {
        &self.value
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    name: String,
    claims: Vec<Claim>,
}

impl Identity {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            claims: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_claim(mut self, kind: impl Into<String>, value: impl Into<String>) -> Self {
        self.claims.push(Claim::new(kind, value));
        self
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn claims(&self) -> &[Claim] {
        &self.claims
    }

    pub fn claim(&self, kind: &str) -> Option<&str> {
        self.claims
            .iter()
            .find(|c| c.kind == kind)
            .map(|c| c.value.as_str())
    }

    pub fn has_claim(&self, kind: &str, value: &str) -> bool {
        self.claims
            .iter()
            .any(|c| c.kind == kind && c.value == value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IpNet {
    addr: IpAddr,
    prefix: u8,
}

impl IpNet {
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, normalize_ip(ip)) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                u32::from(net) & mask == u32::from(ip) & mask
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                u128::from(net) & mask == u128::from(ip) & mask
            }
            _ => false,
        }
    }
}

impl FromStr for IpNet {
    type Err = InvalidProxy;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = || InvalidProxy(text.to_owned());
        let (addr, prefix) = match text.split_once('/') {
            Some((addr, prefix)) => (addr, Some(prefix)),
            None => (text, None),
        };
        let addr = normalize_ip(addr.trim().parse::<IpAddr>().map_err(|_| invalid())?);
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            Some(p) => p.trim().parse::<u8>().map_err(|_| invalid())?,
            None => max,
        };
        if prefix > max {
            return Err(invalid());
        }
        Ok(Self { addr, prefix })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidProxy(pub String);

impl fmt::Display for InvalidProxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}` is not an IP address or CIDR range such as `10.0.0.0/8`",
            self.0
        )
    }
}

impl std::error::Error for InvalidProxy {}

#[derive(Debug, Clone, Default)]
pub struct TrustedProxies(Vec<IpNet>);

impl TrustedProxies {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn parse<I, S>(entries: I) -> Result<Self, InvalidProxy>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        entries
            .into_iter()
            .map(|e| e.as_ref().parse())
            .collect::<Result<Vec<_>, _>>()
            .map(Self)
    }

    pub fn push(&mut self, net: IpNet) {
        self.0.push(net);
    }

    pub fn nets(&self) -> &[IpNet] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn is_trusted(&self, ip: IpAddr) -> bool {
        self.0.iter().any(|net| net.contains(ip))
    }

    pub fn client_ip(&self, peer: Option<IpAddr>, headers: &HeaderMap) -> Option<IpAddr> {
        let peer = normalize_ip(peer?);
        if !self.is_trusted(peer) {
            return Some(peer);
        }
        let mut hops: Vec<IpAddr> = forwarded_for(headers);
        if hops.is_empty() {
            hops = x_forwarded_for(headers);
        }
        if hops.is_empty() {
            return Some(peer);
        }
        hops.iter()
            .rev()
            .find(|ip| !self.is_trusted(**ip))
            .or_else(|| hops.first())
            .copied()
    }
}

fn normalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    }
}

fn parse_hop(text: &str) -> Option<IpAddr> {
    let text = text.trim().trim_matches('"');
    if let Ok(ip) = text.parse::<IpAddr>() {
        return Some(normalize_ip(ip));
    }
    if let Ok(socket) = text.parse::<SocketAddr>() {
        return Some(normalize_ip(socket.ip()));
    }
    let inner = text.strip_prefix('[')?.split(']').next()?;
    inner.parse::<IpAddr>().ok().map(normalize_ip)
}

fn x_forwarded_for(headers: &HeaderMap) -> Vec<IpAddr> {
    let mut hops = Vec::new();
    for value in headers.get_all("x-forwarded-for") {
        let Ok(text) = value.to_str() else {
            return Vec::new();
        };
        for part in text.split(',') {
            match parse_hop(part) {
                Some(ip) => hops.push(ip),
                None => return Vec::new(),
            }
        }
    }
    hops
}

fn forwarded_for(headers: &HeaderMap) -> Vec<IpAddr> {
    let mut hops = Vec::new();
    for value in headers.get_all(header::FORWARDED) {
        let Ok(text) = value.to_str() else {
            return Vec::new();
        };
        for element in text.split(',') {
            let found = element.split(';').find_map(|pair| {
                let (key, value) = pair.split_once('=')?;
                key.trim().eq_ignore_ascii_case("for").then_some(value)
            });
            if let Some(value) = found {
                match parse_hop(value) {
                    Some(ip) => hops.push(ip),
                    None => return Vec::new(),
                }
            }
        }
    }
    hops
}

pub fn generate_request_id() -> String {
    static SEED: OnceLock<u64> = OnceLock::new();
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seed = *SEED.get_or_init(|| RandomState::new().hash_one(SystemTime::now()));
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mixed = RandomState::new().hash_one((seed, n));
    format!("{seed:016x}{:08x}{n:08x}", mixed as u32)
}

fn valid_request_id(value: &HeaderValue) -> Option<&str> {
    let text = value.to_str().ok()?.trim();
    let ok = !text.is_empty()
        && text.len() <= MAX_REQUEST_ID_LEN
        && text.bytes().all(|b| b.is_ascii_graphic());
    ok.then_some(text)
}

#[derive(Default)]
struct Cancellation {
    cancelled: AtomicBool,
    notify: Notify,
}

#[derive(Clone)]
pub struct CancellationToken(Arc<Cancellation>);

impl fmt::Debug for CancellationToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancellationToken")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

impl CancellationToken {
    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire)
    }

    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::Release);
        self.0.notify.notify_waiters();
    }

    pub async fn cancelled(&self) {
        loop {
            let notified = self.0.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

#[derive(Debug, Default)]
struct RouteMatch {
    pattern: Option<String>,
    params: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyError {
    NotStreaming,
    AlreadyTaken,
}

impl fmt::Display for BodyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotStreaming => {
                f.write_str("this endpoint buffers its request body; use `buffered_body`")
            }
            Self::AlreadyTaken => f.write_str("the request body stream was already taken"),
        }
    }
}

impl std::error::Error for BodyError {}

type DataSlot = Box<dyn Any + Send + Sync>;

pub struct RequestContextInner {
    request_id: String,
    method: Method,
    uri: Uri,
    version: Version,
    headers: HeaderMap,
    peer_addr: Option<SocketAddr>,
    client_ip: Option<IpAddr>,
    started_at: Instant,
    started_at_system: SystemTime,
    body_limit: usize,
    route: OnceLock<RouteMatch>,
    query: OnceLock<Vec<(String, String)>>,
    cookies: OnceLock<Vec<(String, String)>>,
    body_mode: OnceLock<BodyMode>,
    body: OnceLock<Bytes>,
    stream: Mutex<Option<Body>>,
    user: RwLock<Option<Arc<Identity>>>,
    authenticated: OnceLock<AuthenticatedIdentity>,
    claims: OnceLock<Arc<dyn Any + Send + Sync>>,
    endpoint: OnceLock<&'static EndpointMetadata>,
    granted: OnceLock<GrantedPrivileges>,
    data: OnceLock<DataSlot>,
    attributes: RwLock<HashMap<String, Arc<dyn Any + Send + Sync>>>,
    cancellation: Arc<Cancellation>,
}

impl fmt::Debug for RequestContextInner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestContext")
            .field("request_id", &self.request_id)
            .field("method", &self.method)
            .field("path", &self.path())
            .field("matched_route", &self.matched_route())
            .field("body_mode", &self.body_mode())
            .field("authenticated", &self.authenticated.get().is_some())
            .finish_non_exhaustive()
    }
}

impl RequestContextInner {
    #[allow(clippy::too_many_arguments)]
    fn assemble(
        request_id: String,
        method: Method,
        uri: Uri,
        version: Version,
        headers: HeaderMap,
        peer_addr: Option<SocketAddr>,
        client_ip: Option<IpAddr>,
        body_limit: usize,
    ) -> Self {
        Self {
            request_id,
            method,
            uri,
            version,
            headers,
            peer_addr,
            client_ip,
            started_at: Instant::now(),
            started_at_system: SystemTime::now(),
            body_limit,
            route: OnceLock::new(),
            query: OnceLock::new(),
            cookies: OnceLock::new(),
            body_mode: OnceLock::new(),
            body: OnceLock::new(),
            stream: Mutex::new(None),
            user: RwLock::new(None),
            authenticated: OnceLock::new(),
            claims: OnceLock::new(),
            endpoint: OnceLock::new(),
            granted: OnceLock::new(),
            data: OnceLock::new(),
            attributes: RwLock::new(HashMap::new()),
            cancellation: Arc::new(Cancellation::default()),
        }
    }

    pub fn request_id(&self) -> &str {
        &self.request_id
    }

    pub fn method(&self) -> &Method {
        &self.method
    }

    pub fn version(&self) -> Version {
        self.version
    }

    pub fn original_uri(&self) -> &Uri {
        &self.uri
    }

    pub fn relative_url(&self) -> &str {
        self.uri
            .path_and_query()
            .map_or_else(|| self.uri.path(), |pq| pq.as_str())
    }

    pub fn path(&self) -> &str {
        self.uri.path()
    }

    pub fn query_string(&self) -> Option<&str> {
        self.uri.query()
    }

    pub fn query_params(&self) -> &[(String, String)] {
        self.query.get_or_init(|| {
            self.uri
                .query()
                .map(|q| form_urlencoded::parse(q.as_bytes()).into_owned().collect())
                .unwrap_or_default()
        })
    }

    pub fn query_param(&self, name: &str) -> Option<&str> {
        lookup(self.query_params(), name)
    }

    pub fn query(&self, name: &str) -> Option<&str> {
        self.query_param(name)
    }

    pub fn query_all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.query_params()
            .iter()
            .filter(move |(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn matched_route(&self) -> Option<&str> {
        self.route.get().and_then(|r| r.pattern.as_deref())
    }

    pub fn route_pattern(&self) -> Option<&str> {
        self.matched_route()
    }

    pub fn route_params(&self) -> &[(String, String)] {
        self.route.get().map_or(&[], |r| r.params.as_slice())
    }

    pub fn route_param(&self, name: &str) -> Option<&str> {
        lookup(self.route_params(), name)
    }

    pub fn path_param(&self, name: &str) -> Option<&str> {
        self.route_param(name)
    }

    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    pub fn header_all<'a>(&'a self, name: &str) -> impl Iterator<Item = &'a str> + 'a {
        self.headers
            .get_all(name)
            .into_iter()
            .filter_map(|v| v.to_str().ok())
    }

    pub fn content_type(&self) -> Option<&str> {
        self.header(header::CONTENT_TYPE.as_str())
    }

    pub fn content_length(&self) -> Option<u64> {
        self.header(header::CONTENT_LENGTH.as_str())
            .and_then(|v| v.trim().parse().ok())
            .or_else(|| self.body.get().map(|b| b.len() as u64))
    }

    pub fn cookies(&self) -> &[(String, String)] {
        self.cookies.get_or_init(|| {
            self.headers
                .get_all(header::COOKIE)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(';'))
                .filter_map(|pair| {
                    let (name, value) = pair.split_once('=')?;
                    let name = name.trim();
                    (!name.is_empty())
                        .then(|| (name.to_owned(), value.trim().trim_matches('"').to_owned()))
                })
                .collect()
        })
    }

    pub fn cookie(&self, name: &str) -> Option<&str> {
        lookup(self.cookies(), name)
    }

    pub fn peer_addr(&self) -> Option<SocketAddr> {
        self.peer_addr
    }

    pub fn client_ip(&self) -> Option<IpAddr> {
        self.client_ip
    }

    pub fn access_token(&self) -> Option<&str> {
        crate::security::bearer_token(self).ok()
    }

    pub fn started_at(&self) -> Instant {
        self.started_at
    }

    pub fn started_at_system(&self) -> SystemTime {
        self.started_at_system
    }

    pub fn elapsed(&self) -> Duration {
        self.started_at.elapsed()
    }

    pub fn body_limit(&self) -> usize {
        self.body_limit
    }

    pub fn body_mode(&self) -> Option<BodyMode> {
        self.body_mode.get().copied()
    }

    pub fn buffered_body(&self) -> Option<&Bytes> {
        self.body.get()
    }

    pub fn body_text(&self) -> Option<&str> {
        self.body.get().and_then(|b| std::str::from_utf8(b).ok())
    }

    pub fn take_body_stream(&self) -> Result<RequestBodyStream, BodyError> {
        if self.body_mode() != Some(BodyMode::Streaming) {
            return Err(BodyError::NotStreaming);
        }
        let body = self
            .stream
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or(BodyError::AlreadyTaken)?;
        Ok(RequestBodyStream {
            body,
            instance: self.path().to_owned(),
        })
    }

    pub fn user(&self) -> Option<Arc<Identity>> {
        self.user
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn is_authenticated(&self) -> bool {
        self.authenticated.get().is_some()
            || self
                .user
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some()
    }

    pub fn set_user(&self, identity: Identity) {
        *self.user.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(identity));
    }

    pub fn clear_user(&self) {
        *self.user.write().unwrap_or_else(PoisonError::into_inner) = None;
    }

    pub fn authenticated(&self) -> Option<&AuthenticatedIdentity> {
        self.authenticated.get()
    }

    pub fn current_user(&self) -> Result<&AuthenticatedIdentity, ContextError> {
        self.authenticated
            .get()
            .ok_or(ContextError::Unauthenticated)
    }

    pub fn claims<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        self.claims
            .get()
            .cloned()
            .and_then(|c| c.downcast::<T>().ok())
    }

    pub(crate) fn set_claims<T: Send + Sync + 'static>(&self, claims: T) -> bool {
        self.claims.set(Arc::new(claims)).is_ok()
    }

    pub(crate) fn install_identity(&self, identity: AuthenticatedIdentity) -> bool {
        let user = identity.to_user();
        if self.authenticated.set(identity).is_err() {
            return false;
        }
        self.set_user(user);
        true
    }

    pub fn endpoint(&self) -> Option<&'static EndpointMetadata> {
        self.endpoint.get().copied()
    }

    pub fn controller_name(&self) -> Option<&'static str> {
        self.endpoint().map(|e| e.controller)
    }

    pub fn handler_name(&self) -> Option<&'static str> {
        self.endpoint().map(|e| e.handler)
    }

    pub fn required_privileges(&self) -> Option<&'static PrivilegeRequirement> {
        self.endpoint().and_then(|e| e.privileges.as_ref())
    }

    pub fn granted_privileges(&self) -> Option<&GrantedPrivileges> {
        self.granted.get()
    }

    pub(crate) fn set_endpoint(&self, endpoint: &'static EndpointMetadata) {
        let _ = self.endpoint.set(endpoint);
    }

    pub(crate) fn set_granted(&self, granted: GrantedPrivileges) -> bool {
        self.granted.set(granted).is_ok()
    }

    pub(crate) fn set_data<T: Send + Sync + 'static>(&self, data: T) -> bool {
        self.data.set(Box::new(data)).is_ok()
    }

    pub fn has_data(&self) -> bool {
        self.data.get().is_some()
    }

    fn data_as<T: 'static>(&self) -> Option<&T> {
        self.data
            .get()
            .and_then(|d| d.downcast_ref::<T>())
            .or_else(|| (&() as &dyn Any).downcast_ref::<T>())
    }

    pub fn set_attribute<T: Any + Send + Sync>(&self, key: impl Into<String>, value: T) {
        self.attributes
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.into(), Arc::new(value));
    }

    pub fn attribute<T: Any + Send + Sync>(&self, key: &str) -> Option<Arc<T>> {
        let value = self
            .attributes
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .cloned()?;
        value.downcast::<T>().ok()
    }

    pub fn remove_attribute(&self, key: &str) -> bool {
        self.attributes
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key)
            .is_some()
    }

    pub fn attribute_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .attributes
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect();
        keys.sort_unstable();
        keys
    }

    pub fn cancellation_token(&self) -> CancellationToken {
        CancellationToken(Arc::clone(&self.cancellation))
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancellation.cancelled.load(Ordering::Acquire)
    }

    pub fn cancel(&self) {
        self.cancellation_token().cancel();
    }

    pub async fn cancelled(&self) {
        CancellationToken(Arc::clone(&self.cancellation))
            .cancelled()
            .await;
    }

    pub(crate) fn set_route(&self, pattern: Option<String>, params: Vec<(String, String)>) {
        let _ = self.route.set(RouteMatch { pattern, params });
    }

    pub(crate) fn set_buffered(&self, bytes: Bytes) {
        let _ = self.body_mode.set(BodyMode::Buffered);
        let _ = self.body.set(bytes);
    }

    pub(crate) fn set_stream(&self, body: Body) {
        let _ = self.body_mode.set(BodyMode::Streaming);
        *self.stream.lock().unwrap_or_else(PoisonError::into_inner) = Some(body);
    }
}

pub struct RequestContext<T = ()> {
    inner: Arc<RequestContextInner>,
    _data: PhantomData<fn() -> T>,
}

impl<T> Clone for RequestContext<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
            _data: PhantomData,
        }
    }
}

impl<T> fmt::Debug for RequestContext<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.fmt(f)
    }
}

impl<T> Deref for RequestContext<T> {
    type Target = RequestContextInner;

    fn deref(&self) -> &RequestContextInner {
        &self.inner
    }
}

impl RequestContext {
    pub fn builder() -> RequestContextBuilder {
        RequestContextBuilder::default()
    }

    pub(crate) fn from_request(
        method: &Method,
        uri: &Uri,
        version: Version,
        headers: &HeaderMap,
        extensions: &Extensions,
        trusted: &TrustedProxies,
        body_limit: usize,
    ) -> Self {
        let peer_addr = extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(addr)| *addr);
        let uri = extensions
            .get::<axum::extract::OriginalUri>()
            .map_or(uri, |original| &original.0);
        let request_id = headers
            .get(REQUEST_ID_HEADER)
            .and_then(valid_request_id)
            .map_or_else(generate_request_id, str::to_owned);
        Self::wrap(RequestContextInner::assemble(
            request_id,
            method.clone(),
            uri.clone(),
            version,
            headers.clone(),
            peer_addr,
            trusted.client_ip(peer_addr.map(|a| a.ip()), headers),
            body_limit,
        ))
    }

    fn wrap(inner: RequestContextInner) -> Self {
        Self {
            inner: Arc::new(inner),
            _data: PhantomData,
        }
    }

    pub fn from_extensions(extensions: &Extensions) -> Option<RequestContext> {
        extensions.get::<RequestContext>().cloned()
    }
}

impl<T: 'static> RequestContext<T> {
    pub fn data(&self) -> &T {
        match self.inner.data_as::<T>() {
            Some(data) => data,
            None => unreachable!(
                "RequestContext<T> handles are only created when data of type T is present"
            ),
        }
    }

    pub fn typed<U: 'static>(&self) -> Option<RequestContext<U>> {
        self.inner.data_as::<U>().map(|_| RequestContext {
            inner: Arc::clone(&self.inner),
            _data: PhantomData,
        })
    }
}

impl<T> RequestContext<T> {
    pub fn base(&self) -> RequestContext {
        RequestContext {
            inner: Arc::clone(&self.inner),
            _data: PhantomData,
        }
    }

    pub fn inner(&self) -> &RequestContextInner {
        &self.inner
    }

    pub fn same_request<U>(&self, other: &RequestContext<U>) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    pub fn downgrade(&self) -> WeakRequestContext {
        WeakRequestContext(Arc::downgrade(&self.inner))
    }
}

#[derive(Clone, Default)]
pub struct WeakRequestContext(Weak<RequestContextInner>);

impl fmt::Debug for WeakRequestContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WeakRequestContext")
            .field("alive", &(self.0.strong_count() > 0))
            .finish()
    }
}

impl WeakRequestContext {
    pub fn upgrade(&self) -> Option<RequestContext> {
        self.0.upgrade().map(|inner| RequestContext {
            inner,
            _data: PhantomData,
        })
    }

    pub fn is_alive(&self) -> bool {
        self.0.strong_count() > 0
    }
}

impl<T, S> FromRequestParts<S> for RequestContext<T>
where
    T: Send + Sync + 'static,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let base = parts
            .extensions
            .get::<RequestContext>()
            .ok_or_else(|| AppError::from(ContextError::Unavailable))?;
        base.typed::<T>()
            .ok_or_else(|| AppError::from(ContextError::DataUnavailable))
    }
}

fn lookup<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

pub struct RequestBodyStream {
    body: Body,
    instance: String,
}

impl fmt::Debug for RequestBodyStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestBodyStream").finish_non_exhaustive()
    }
}

impl RequestBodyStream {
    pub async fn next_chunk(&mut self) -> Result<Option<Bytes>, AppError> {
        loop {
            match self.body.frame().await {
                None => return Ok(None),
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data()
                        && !data.is_empty()
                    {
                        return Ok(Some(data));
                    }
                }
                Some(Err(error)) => return Err(body_read_error(&error, &self.instance)),
            }
        }
    }

    pub fn into_body(self) -> Body {
        self.body
    }
}

pub(crate) fn body_read_error(error: &axum::Error, instance: &str) -> AppError {
    if is_length_limit(error) {
        AppError::new(content_too_large(instance))
    } else {
        AppError::of_type(
            &crate::problem::types::INVALID_REQUEST_BODY,
            "The request body could not be read.",
        )
    }
}

pub(crate) fn is_length_limit(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(e) = current {
        if e.is::<LengthLimitError>() {
            return true;
        }
        current = e.source();
    }
    false
}

pub(crate) fn content_too_large(instance: &str) -> ProblemDetails {
    ProblemDetails::from_status(StatusCode::PAYLOAD_TOO_LARGE)
        .with_detail("The request body exceeds the configured size limit.")
        .with_instance(instance)
}

pub(crate) fn limited(body: Body, limit: usize) -> Body {
    Body::new(Limited::new(body, limit))
}

pub(crate) async fn buffer_body(body: Body, limit: usize) -> Result<Bytes, axum::Error> {
    match Limited::new(body, limit).collect().await {
        Ok(collected) => Ok(collected.to_bytes()),
        Err(error) => Err(axum::Error::new(error)),
    }
}

pub(crate) struct CancelOnDrop(Option<CancellationToken>);

impl CancelOnDrop {
    pub(crate) fn new(context: &RequestContextInner) -> Self {
        Self(Some(context.cancellation_token()))
    }

    pub(crate) fn disarm(mut self) {
        self.0 = None;
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(token) = self.0.take() {
            token.cancel();
        }
    }
}

pub struct RequestContextBuilder<T = ()> {
    method: Option<Method>,
    uri: Option<String>,
    headers: Vec<(String, String)>,
    body: Option<Bytes>,
    stream: Option<Body>,
    request_id: Option<String>,
    peer_addr: Option<SocketAddr>,
    client_ip: Option<IpAddr>,
    route: Option<String>,
    route_params: Vec<(String, String)>,
    user: Option<Identity>,
    authenticated: Option<AuthenticatedIdentity>,
    endpoint: Option<&'static EndpointMetadata>,
    granted: Option<GrantedPrivileges>,
    data: Option<DataSlot>,
    body_limit: Option<usize>,
    _data: PhantomData<fn() -> T>,
}

impl Default for RequestContextBuilder {
    fn default() -> Self {
        Self {
            method: None,
            uri: None,
            headers: Vec::new(),
            body: None,
            stream: None,
            request_id: None,
            peer_addr: None,
            client_ip: None,
            route: None,
            route_params: Vec::new(),
            user: None,
            authenticated: None,
            endpoint: None,
            granted: None,
            data: None,
            body_limit: None,
            _data: PhantomData,
        }
    }
}

impl<T> fmt::Debug for RequestContextBuilder<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestContextBuilder")
            .field("method", &self.method)
            .field("uri", &self.uri)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub struct ContextBuildError(String);

impl fmt::Display for ContextBuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid request context: {}", self.0)
    }
}

impl std::error::Error for ContextBuildError {}

impl<T: 'static> RequestContextBuilder<T> {
    #[must_use]
    pub fn method(mut self, method: Method) -> Self {
        self.method = Some(method);
        self
    }

    #[must_use]
    pub fn uri(mut self, uri: impl Into<String>) -> Self {
        self.uri = Some(uri.into());
        self
    }

    #[must_use]
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    #[must_use]
    pub fn body(mut self, body: impl Into<Bytes>) -> Self {
        self.body = Some(body.into());
        self.stream = None;
        self
    }

    #[must_use]
    pub fn json_body(self, body: impl Into<Bytes>) -> Self {
        self.header(header::CONTENT_TYPE.as_str(), "application/json")
            .body(body)
    }

    #[must_use]
    pub fn streaming_body(mut self, body: Body) -> Self {
        self.stream = Some(body);
        self.body = None;
        self
    }

    #[must_use]
    pub fn request_id(mut self, id: impl Into<String>) -> Self {
        self.request_id = Some(id.into());
        self
    }

    #[must_use]
    pub fn peer_addr(mut self, addr: SocketAddr) -> Self {
        self.peer_addr = Some(addr);
        self
    }

    #[must_use]
    pub fn client_ip(mut self, ip: IpAddr) -> Self {
        self.client_ip = Some(ip);
        self
    }

    #[must_use]
    pub fn route(mut self, pattern: impl Into<String>) -> Self {
        self.route = Some(pattern.into());
        self
    }

    #[must_use]
    pub fn route_param(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.route_params.push((name.into(), value.into()));
        self
    }

    #[must_use]
    pub fn authenticated(mut self, identity: AuthenticatedIdentity) -> Self {
        self.authenticated = Some(identity);
        self
    }

    #[must_use]
    pub fn user(mut self, identity: Identity) -> Self {
        self.user = Some(identity);
        self
    }

    #[must_use]
    pub fn endpoint(mut self, endpoint: &'static EndpointMetadata) -> Self {
        self.endpoint = Some(endpoint);
        self
    }

    #[must_use]
    pub fn granted(mut self, granted: GrantedPrivileges) -> Self {
        self.granted = Some(granted);
        self
    }

    #[must_use]
    pub fn body_limit(mut self, limit: usize) -> Self {
        self.body_limit = Some(limit);
        self
    }

    pub fn data<U: Send + Sync + 'static>(self, data: U) -> RequestContextBuilder<U> {
        RequestContextBuilder {
            method: self.method,
            uri: self.uri,
            headers: self.headers,
            body: self.body,
            stream: self.stream,
            request_id: self.request_id,
            peer_addr: self.peer_addr,
            client_ip: self.client_ip,
            route: self.route,
            route_params: self.route_params,
            user: self.user,
            authenticated: self.authenticated,
            endpoint: self.endpoint,
            granted: self.granted,
            data: Some(Box::new(data)),
            body_limit: self.body_limit,
            _data: PhantomData,
        }
    }

    pub fn build(self) -> Result<RequestContext<T>, ContextBuildError> {
        let uri: Uri = self
            .uri
            .as_deref()
            .unwrap_or("/")
            .parse()
            .map_err(|e: http::uri::InvalidUri| ContextBuildError(e.to_string()))?;
        let mut headers = HeaderMap::new();
        for (name, value) in &self.headers {
            let name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|e| ContextBuildError(e.to_string()))?;
            let value =
                HeaderValue::from_str(value).map_err(|e| ContextBuildError(e.to_string()))?;
            headers.append(name, value);
        }
        let request_id = self.request_id.unwrap_or_else(|| {
            headers
                .get(REQUEST_ID_HEADER)
                .and_then(valid_request_id)
                .map_or_else(generate_request_id, str::to_owned)
        });
        let client_ip = self
            .client_ip
            .or_else(|| self.peer_addr.map(|a| normalize_ip(a.ip())));
        let inner = RequestContextInner::assemble(
            request_id,
            self.method.unwrap_or(Method::GET),
            uri,
            Version::HTTP_11,
            headers,
            self.peer_addr,
            client_ip,
            self.body_limit.unwrap_or(DEFAULT_BODY_LIMIT),
        );
        if self.route.is_some() || !self.route_params.is_empty() {
            inner.set_route(self.route, self.route_params);
        }
        match (self.body, self.stream) {
            (Some(bytes), _) => inner.set_buffered(bytes),
            (None, Some(stream)) => inner.set_stream(limited(stream, inner.body_limit)),
            (None, None) => inner.set_buffered(Bytes::new()),
        }
        if let Some(user) = self.user {
            inner.set_user(user);
        }
        if let Some(identity) = self.authenticated {
            inner.install_identity(identity);
        }
        if let Some(endpoint) = self.endpoint {
            inner.set_endpoint(endpoint);
        }
        if let Some(granted) = self.granted {
            inner.set_granted(granted);
        }
        if let Some(data) = self.data {
            let _ = inner.data.set(data);
        }
        let base = RequestContext::wrap(inner);
        base.typed::<T>().ok_or_else(|| {
            ContextBuildError(format!(
                "custom data of type `{}` was not provided",
                std::any::type_name::<T>()
            ))
        })
    }
}

tokio::task_local! {
    static CURRENT_CONTEXT: RequestContext;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextError {
    Unavailable,
    DataUnavailable,
    Unauthenticated,
}

impl fmt::Display for ContextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unavailable => {
                "no request context is available: the code runs outside an HTTP request, or in a task \
                 spawned without RequestContextAccessor::spawn / propagate"
            }
            Self::DataUnavailable => {
                "the request context has no custom data of the requested type: it is not initialized \
                 yet (authentication runs before the context initializer), or the server uses a \
                 different context data type"
            }
            Self::Unauthenticated => "the request has no verified identity",
        })
    }
}

#[derive(Debug)]
struct ContextFailure(ContextError);

impl fmt::Display for ContextFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for ContextFailure {}

impl From<ContextError> for AppError {
    fn from(error: ContextError) -> Self {
        match error {
            ContextError::Unauthenticated => crate::security::AuthError::MissingCredentials.into(),
            other => AppError::internal(ContextFailure(other)),
        }
    }
}

pub struct RequestContextAccessor<T = ()> {
    _data: PhantomData<fn() -> T>,
}

impl<T> fmt::Debug for RequestContextAccessor<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestContextAccessor")
            .field("data", &std::any::type_name::<T>())
            .finish()
    }
}

impl<T> Default for RequestContextAccessor<T> {
    fn default() -> Self {
        Self { _data: PhantomData }
    }
}

impl RequestContextAccessor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn scope<F: std::future::Future>(
        context: RequestContext,
        future: F,
    ) -> impl std::future::Future<Output = F::Output> {
        CURRENT_CONTEXT.scope(context, future)
    }

    pub fn sync_scope<R>(context: RequestContext, f: impl FnOnce() -> R) -> R {
        CURRENT_CONTEXT.sync_scope(context, f)
    }
}

impl<T: Send + Sync + 'static> RequestContextAccessor<T> {
    pub fn typed() -> Self {
        Self::default()
    }

    pub fn current(&self) -> Result<RequestContext<T>, ContextError> {
        let base = CURRENT_CONTEXT
            .try_with(RequestContext::clone)
            .map_err(|_| ContextError::Unavailable)?;
        base.typed::<T>().ok_or(ContextError::DataUnavailable)
    }

    pub fn is_available(&self) -> bool {
        CURRENT_CONTEXT.try_with(|_| ()).is_ok()
    }

    pub fn with<R>(&self, f: impl FnOnce(&RequestContextInner) -> R) -> Result<R, ContextError> {
        CURRENT_CONTEXT
            .try_with(|context| f(context))
            .map_err(|_| ContextError::Unavailable)
    }

    pub fn propagate<F: std::future::Future>(
        &self,
        future: F,
    ) -> Result<impl std::future::Future<Output = F::Output> + use<F, T>, ContextError> {
        let context = CURRENT_CONTEXT
            .try_with(RequestContext::clone)
            .map_err(|_| ContextError::Unavailable)?;
        Ok(CURRENT_CONTEXT.scope(context, future))
    }

    pub fn spawn<F>(&self, future: F) -> Result<tokio::task::JoinHandle<F::Output>, ContextError>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let scoped = self.propagate(future)?;
        Ok(tokio::spawn(scoped))
    }
}

#[diagnostic::on_unimplemented(
    message = "`{Self}` does not initialize request context data of type `{T}`",
    note = "implement `unvs::web::context::ContextInitializer<{T}>` for it; its `initialize` builds the data from the authenticated base context"
)]
pub trait ContextInitializer<T>: Send + Sync + 'static {
    fn initialize<'a>(
        &'a self,
        context: &'a RequestContext,
    ) -> unvs_commons::BoxFuture<'a, Result<T, AppError>>;
}

pub(crate) fn with_current<R>(f: impl FnOnce(&RequestContextInner) -> R) -> Option<R> {
    CURRENT_CONTEXT.try_with(|context| f(context)).ok()
}
