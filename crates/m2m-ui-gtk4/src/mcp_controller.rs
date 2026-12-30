//! GTK operations backed by the authoritative visible page and shared scene
//! settings. Until a route owns the actual page controller, return a precise
//! refusal rather than pretending a remote change succeeded.
use crate::{app_state::Observations, settings::SharedSettings};
use gtk::prelude::*;
use mesh2motion_rust_fork_desktop_mcp::{
    AuthoringErrorCode as Error, AuthoringOperation as Op, AuthoringRequest, AuthoringResponse,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, rc::Rc};
pub const PAGE_NAMES: [&str; 5] = [
    "Explore",
    "Use Your Model",
    "Use Your Rigged Model",
    "Remix",
    "New Animation",
];
pub const PAGE_KEYS: [&str; 5] = ["explore", "create", "retarget", "remix", "new-animation"];
pub struct Controller {
    pub stack: gtk::Stack,
    pub tabs: Rc<RefCell<Vec<gtk::Button>>>,
    pub observations: Observations,
    pub settings: SharedSettings,
    pub explore: crate::explore::ExploreAuthority,
    pub author: Option<crate::author_view::AuthorAuthority>,
    pub remix: Option<crate::remix_ui::RemixAuthority>,
    pub retarget: Option<crate::retarget_view::RetargetAuthority>,
    pub rigging: Option<crate::rigging_view::RiggingAuthority>,
    pub artifacts: Rc<RefCell<crate::managed_artifact::ManagedArtifacts>>,
}
pub(crate) fn viewport_state_for(
    page: &str,
    observations: &Observations,
    s: crate::settings::SceneSettings,
) -> Result<Value, Error> {
    let o = observations.get(page).ok_or(Error::RigUnavailable)?;
    let interacting = observations.interacting(page);
    let r = o.render;
    // An autonomous orbit is not a stale revision merely because it
    // advances between requests. Include the actual camera when stationary.
    let camera = if s.turntable > 0. {
        Value::Null
    } else {
        json!([r.camera, r.camera_target])
    };
    let token = serde_json::to_vec(&json!([
        page,
        camera,
        interacting,
        r.bones,
        r.wire,
        s.grid,
        s.light_multiplier,
        s.turntable
    ]))
    .map_err(|_| Error::Internal)?;
    let digest = Sha256::digest(token)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    Ok(
        json!({"state_token":digest,"camera":{"position":r.camera,"target":r.camera_target,"enabled":true,"min_distance":0.5,"max_distance":30.0,"interacting":interacting,"transition_active":false},
          "floor_grid":s.grid,"light_multiplier":s.light_multiplier,"turntable_speed":s.turntable,
          "wireframe":r.wire,"skeleton_visible":r.bones}),
    )
}
/// Shared Explore/Create input validation. The owner camera stores orbit
/// parameters; this converts an exact physical eye/pivot without changing it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ViewportCameraPlan {
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
}
pub(crate) fn viewport_camera_plan(
    p: &Value,
    prior_yaw: f32,
    base_fit_distance: f32,
    next: crate::settings::SceneSettings,
) -> Result<Option<ViewportCameraPlan>, (Error, &'static str)> {
    let read = |key: &str| -> Result<Option<[f32; 3]>, (Error, &'static str)> {
        let Some(v) = p.get(key) else { return Ok(None) };
        let invalid = (Error::BadRequest, "Invalid camera coordinates");
        let a = v.as_array().filter(|a| a.len() == 3).ok_or(invalid)?;
        let mut out = [0.; 3];
        for (v, x) in a.iter().zip(&mut out) {
            *x = v.as_f64().filter(|x| x.is_finite() && x.abs() <= 1000.)
                .ok_or(invalid)? as f32;
        }
        Ok(Some(out))
    };
    let (eye, target) = match (read("camera_position")?, read("camera_target")?) {
        (None, None) => return Ok(None),
        (Some(eye), Some(target)) => (eye, target),
        _ => return Err((Error::BadRequest, "Position and target are required together")),
    };
    if next.turntable > 0. {
        return Err((Error::SessionConflict, "Stop turntable before changing camera"));
    }
    let d = std::array::from_fn::<_, 3, _>(|i| eye[i] - target[i]);
    let distance = d.iter().map(|x| x * x).sum::<f32>().sqrt();
    if !distance.is_finite() || !(0.5..=30.).contains(&distance)
        || !base_fit_distance.is_finite() || base_fit_distance <= 0.
    {
        return Err((Error::BadRequest, "Camera distance outside 0.5–30 scene units"));
    }
    let horizontal = d[0].hypot(d[2]);
    Ok(Some(ViewportCameraPlan {
        eye, target,
        yaw: if horizontal > 1e-8 { d[0].atan2(d[2]) } else { prior_yaw },
        pitch: d[1].atan2(horizontal),
        zoom: distance / base_fit_distance,
    }))
}
pub(crate) fn viewport_overlay_plan(
    p: &Value,
    bones: bool,
    wire: bool,
) -> Result<(bool, bool), Error> {
    let read = |key: &str, prior: bool| p.get(key).map_or(Ok(prior), |v| v.as_bool().ok_or(Error::BadRequest));
    Ok((read("skeleton_visible", bones)?, read("wireframe", wire)?))
}
pub(crate) fn viewport_camera_matches(
    camera: ViewportCameraPlan, render: &crate::viewport::RenderObservation,
) -> bool {
    let close = |a: [f32; 3], b: [f32; 3]| {
        a.into_iter().zip(b).all(|(a, b)| (a - b).abs() < 0.00005)
    };
    close(render.camera, camera.eye) && close(render.camera_target, camera.target)
}

impl Controller {
    pub fn capture_snapshot(
        &self,
        req: &mesh2motion_rust_fork_desktop_mcp::PoseObservationRequest,
    ) -> Result<crate::author::AuthorDraft, mesh2motion_rust_fork_desktop_mcp::PoseObservationError>
    {
        if self.page() != "New Animation" || self.observations.interacting("New Animation") {
            return Err(req.error(
                "SESSION_CONFLICT",
                "Native authoring page must be active and not interacting",
            ));
        }
        self.author
            .as_ref()
            .ok_or_else(|| req.error("RIG_UNAVAILABLE", "No native authoring owner"))?
            .snapshot_for_capture(req)
    }
    pub fn page(&self) -> String {
        self.stack
            .visible_child_name()
            .map(|v| v.to_string())
            .unwrap_or_default()
    }
    fn viewport_state(&self) -> Result<Value, Error> {
        viewport_state_for(&self.page(), &self.observations, *self.settings.borrow())
    }
    fn viewport_settings_plan(
        &self,
        p: &Value,
        camera_controls: bool,
    ) -> Result<crate::settings::SceneSettings, Error> {
        let previous = self.viewport_state()?;
        if self.observations.interacting(&self.page()) {
            return Err(Error::SessionConflict);
        }
        if p["expected_state_token"] != previous["state_token"] {
            return Err(Error::StaleRevision);
        }
        let map = p.as_object().ok_or(Error::BadRequest)?;
        if map.keys().any(|k| {
            !matches!(
                k.as_str(),
                "expected_state_token" | "floor_grid" | "light_multiplier" | "turntable_speed"
            ) && !(camera_controls
                && matches!(
                    k.as_str(),
                    "camera_position" | "camera_target" | "wireframe" | "skeleton_visible"
                ))
        }) {
            // The camera controller and pointer conflict gates must be wired
            // first; no partial apply to the scene when an unsupported field
            // is included.
            return Err(Error::UnknownOperation);
        }
        let mut next = *self.settings.borrow();
        if let Some(v) = p.get("floor_grid") {
            next.grid = v.as_bool().ok_or(Error::BadRequest)?;
        }
        if let Some(v) = p.get("light_multiplier") {
            let f = v
                .as_f64()
                .filter(|v| v.is_finite() && (0.1..=2.).contains(v))
                .ok_or(Error::BadRequest)?;
            next.light_multiplier = f as f32;
        }
        if let Some(v) = p.get("turntable_speed") {
            let f = v
                .as_f64()
                .filter(|v| v.is_finite() && (0.0..=8.0).contains(v))
                .ok_or(Error::BadRequest)?;
            next.turntable = f as f32;
        }
        Ok(next)
    }
    fn viewport_set(&self, p: &Value) -> Result<Value, Error> {
        let next = self.viewport_settings_plan(p, false)?;
        *self.settings.borrow_mut() = next;
        self.viewport_state()
    }
    fn rig_catalog(&self) -> Result<Value, Error> {
        let obs = self
            .observations
            .get(&self.page())
            .ok_or(Error::RigUnavailable)?;
        let rows = &obs.render.rest;
        if rows.is_empty() {
            return Err(Error::RigUnavailable);
        }
        let identity = m2m_document::rig_identity_v1(&obs.skeleton_type, rows)
            .map_err(|_| Error::RigMismatch)?;
        let bones=identity.bones.iter().zip(rows.iter()).map(|(b,r)|json!({
            "id":b.id,"display_name":b.display_name,"index":b.index,"parent_id":b.parent_id,
            "local_position":r.rest.position,"local_quaternion":r.rest.quaternion,"local_scale":r.rest.scale
        })).collect::<Vec<_>>();
        Ok(
            json!({"rig":{"identifier":obs.skeleton_type,"fingerprint":identity.fingerprint},"bones":bones}),
        )
    }
    pub fn disconnected(&self, req: &AuthoringRequest) {
        self.artifacts.borrow_mut().cancel_session(&req.session_id);
        if let Some(retarget) = &self.retarget {
            retarget.cancel_session(&req.session_id);
        }
        if let Some(rigging) = &self.rigging {
            rigging.cancel_session(&req.session_id);
        }
        if let Some(author) = &self.author {
            author.disconnected(&req.session_id);
        }
    }

    pub fn dispatch_native(&self, req: &AuthoringRequest) -> crate::mcp::NativeDispatch {
        use crate::mcp::NativeDispatch as D;
        self.artifacts.borrow_mut().prune();
        if req.operation == Op::SessionCancel {
            self.artifacts.borrow_mut().cancel_session(&req.session_id);
            if let Some(retarget) = &self.retarget {
                retarget.cancel_session(&req.session_id);
            }
            if let Some(rigging) = &self.rigging {
                rigging.cancel_session(&req.session_id);
            }
        }
        if matches!(req.operation, Op::ExportChunk | Op::ExportRelease)
            || (req.operation == Op::ExportPrepare && self.page() == "Remix")
        {
            let action = match req.operation {
                Op::ExportChunk => self.artifacts.borrow_mut().chunk(req),
                Op::ExportRelease => self.artifacts.borrow_mut().release(req),
                Op::ExportPrepare => self
                    .remix
                    .as_ref()
                    .ok_or((
                        Error::RigUnavailable,
                        "Native Remix page unavailable".into(),
                    ))
                    .and_then(|r| r.export_snapshot(req))
                    .and_then(|s| self.artifacts.borrow_mut().prepare(req, s)),
                _ => unreachable!(),
            };
            return D::Immediate(match action {
                Ok(data) => req.success_response(data),
                Err((code, message)) => req.error_response(req.error(code, &message)),
            });
        }
        let page = self.page();
        if req.operation == Op::ViewportSet && matches!(page.as_str(), "Explore" | "Use Your Model") {
            let next = match self.viewport_settings_plan(&req.payload, true) {
                Ok(next) => next,
                Err(e) => return D::Immediate(req.error_response(
                    req.error(e, "Invalid or stale visible viewport operation"),
                )),
            };
            let dispatch = if page == "Explore" {
                self.explore.viewport_set(req, self.observations.clone(), next)
            } else if let Some(rigging) = &self.rigging {
                rigging.viewport_set(req, next)
            } else {
                return D::Immediate(req.error_response(req.error(
                    Error::RigUnavailable, "Native Create viewport unavailable",
                )));
            };
            return match dispatch {
                D::Deferred(mut poll) => {
                    let stack = self.stack.clone();
                    let r = req.clone();
                    D::Deferred(Box::new(move |cancel| {
                        if cancel {
                            return poll(true);
                        }
                        if stack.visible_child_name().as_deref() != Some(page.as_str()) {
                            poll(true);
                            return Some(r.error_response(r.error(
                                Error::SessionConflict,
                                "GUI changed page before camera acceptance",
                            )));
                        }
                        poll(false)
                    }))
                }
                immediate => immediate,
            };
        }
        if req.operation == Op::DraftAttachStatus && self.page() != "New Animation" {
            return D::Immediate(req.success_response(json!({"available":false,
                "reason":"Ask the owner to allow one MCP session in the New Animation editor."})));
        }
        if req.operation == Op::DraftAttach && self.page() != "New Animation" {
            return D::Immediate(req.error_response(req.error(
                Error::SessionConflict,
                "The owner-authorized New Animation editor must be active",
            )));
        }
        if let Some(author) = &self.author {
            if matches!(
                req.operation,
                Op::SavedCatalog | Op::SavedGet | Op::SavedDelete
            ) {
                return author.dispatch(req);
            }
            if req.operation == Op::ApplicationSetPage
                && author.active()
                && req.payload["page"] != "new-animation"
            {
                return D::Immediate(req.error_response(req.error(
                    Error::SessionConflict,
                    "Finish or return the native agent draft before navigating",
                )));
            }
            if (self.page() == "New Animation"
                && matches!(
                    req.operation,
                    Op::ApplicationSelectRig
                        | Op::DraftCreate
                        | Op::DraftAttachStatus
                        | Op::DraftAttach
                        | Op::SavedOpen
                        | Op::SavedDelete
                        | Op::DraftCommit
                        | Op::DraftUndo
                        | Op::DraftSetKeyframes
                        | Op::DraftValidate
                        | Op::DraftPreviewStart
                        | Op::DraftPreviewStop
                        | Op::DraftCancel
                        | Op::DraftExport
                        | Op::DraftImport
                        | Op::DraftEditHistory
                        | Op::DraftEditUndo
                        | Op::DraftEditRedo
                        | Op::SessionStatus
                        | Op::SessionCancel
                ))
                || (author.active()
                    && matches!(req.operation, Op::SessionCancel | Op::SessionStatus))
            {
                return match author.dispatch(req) {
                    D::Deferred(mut poll) => {
                        let stack = self.stack.clone();
                        let request = req.clone();
                        D::Deferred(Box::new(move |cancel| {
                            if cancel {
                                return poll(true);
                            }
                            if stack.visible_child_name().as_deref() != Some("New Animation") {
                                poll(true);
                                return Some(request.error_response(request.error(
                                    Error::SessionConflict,
                                    "GUI changed pages before preview acceptance",
                                )));
                            }
                            poll(false)
                        }))
                    }
                    immediate => immediate,
                };
            }
        }
        if self.page() == "Use Your Model" {
            if matches!(req.operation, Op::LibraryCatalog | Op::LibraryStatus | Op::LibraryPlayback) {
                return D::Immediate(req.error_response(req.error(
                    Error::SessionConflict,
                    "The animation library is the Explore playback surface. To test the actual Create rig, bind with open_weight_painting=true, read rigging_get_state.weight_test.test_animations, then use rigging_weight_test_mode with an exact listed ID. Create Test is a rig preview, not the Explore library.",
                )));
            }
            if let Some(rigging) = &self.rigging {
                if req.operation == Op::ApplicationSetPage
                    && req.payload["page"] != "create"
                    && rigging.busy()
                {
                    return D::Immediate(req.error_response(req.error(
                        Error::SessionConflict,
                        "Finish native rigging input before navigating",
                    )));
                }
                if matches!(
                    req.operation,
                    Op::RiggingState
                        | Op::RiggingLoadReference
                        | Op::RiggingSelectTemplate
                        | Op::RiggingGeometryReview
                        | Op::RiggingBranchReview
                        | Op::RiggingBind
                        | Op::RiggingTransformModel
                        | Op::RiggingEditBone
                        | Op::RiggingUndo
                        | Op::RiggingRedo
                        | Op::RiggingImportBegin
                        | Op::RiggingImportChunk
                        | Op::RiggingImportFinish
                        | Op::RiggingImportAbort
                        | Op::RiggingWeightPreview
                        | Op::RiggingMeshVertices
                        | Op::RiggingPaintVertices
                        | Op::RiggingWeightUndo
                        | Op::RiggingWeightRedo
                        | Op::RiggingWeightTestMode
                        | Op::RiggingWeightFinish
                ) {
                    return match rigging.dispatch(req) {
                        D::Deferred(mut poll) => {
                            let stack = self.stack.clone();
                            let request = req.clone();
                            D::Deferred(Box::new(move |cancel| {
                                if cancel {
                                    return poll(true);
                                }
                                if stack.visible_child_name().as_deref() != Some("Use Your Model") {
                                    poll(true);
                                    return Some(request.error_response(request.error(
                                        Error::SessionConflict,
                                        "GUI changed page before native rigging frame acceptance",
                                    )));
                                }
                                poll(false)
                            }))
                        }
                        immediate => immediate,
                    };
                }
            }
        }
        if self.page() == "Use Your Rigged Model" {
            if let Some(retarget) = &self.retarget {
                if req.operation == Op::ExportPrepare {
                    return match retarget.export(req, self.artifacts.clone()) {
                        D::Deferred(mut poll) => {
                            let stack = self.stack.clone();
                            let request = req.clone();
                            D::Deferred(Box::new(move |cancel| {
                                if cancel {
                                    return poll(true);
                                }
                                if stack.visible_child_name().as_deref()
                                    != Some("Use Your Rigged Model")
                                {
                                    poll(true);
                                    return Some(request.error_response(request.error(
                                        Error::SessionConflict,
                                        "GUI changed page during native Retarget export",
                                    )));
                                }
                                poll(false)
                            }))
                        }
                        immediate => immediate,
                    };
                }
                if req.operation == Op::ApplicationSetPage
                    && req.payload["page"] != "retarget"
                    && retarget.busy()
                {
                    return D::Immediate(req.error_response(req.error(
                        Error::SessionConflict,
                        "Finish native Retarget input before navigating",
                    )));
                }
                if matches!(
                    req.operation,
                    Op::RetargetState
                        | Op::RetargetSelectSource
                        | Op::RetargetAutoMap
                        | Op::RetargetSetMapping
                        | Op::RetargetChainCoverage
                        | Op::RetargetSeamReview
                        | Op::RetargetMotionEvidence
                        | Op::RetargetSetMotionLimits
                        | Op::RetargetSetAdaptiveChains
                        | Op::RetargetContinue
                        | Op::RetargetListingState
                        | Op::RetargetPlayback
                        | Op::RetargetArmExtension
                        | Op::RetargetBack
                        | Op::RiggingImportBegin
                        | Op::RiggingImportChunk
                        | Op::RiggingImportFinish
                        | Op::RiggingImportAbort
                ) {
                    return match retarget.dispatch(req) {
                        D::Deferred(mut poll) => {
                            let stack = self.stack.clone();
                            let request = req.clone();
                            D::Deferred(Box::new(move |cancel| {
                                if cancel {
                                    return poll(true);
                                }
                                if stack.visible_child_name().as_deref()
                                    != Some("Use Your Rigged Model")
                                {
                                    poll(true);
                                    return Some(request.error_response(request.error(
                                        Error::SessionConflict,
                                        "GUI changed page before Retarget frame acceptance",
                                    )));
                                }
                                poll(false)
                            }))
                        }
                        immediate => immediate,
                    };
                }
            }
        }
        if self.page() == "Remix"
            && matches!(
                req.operation,
                Op::RemixState | Op::RemixSetSlots | Op::RemixPlayback
            )
        {
            let Some(remix) = &self.remix else {
                return D::Immediate(req.error_response(
                    req.error(Error::RigUnavailable, "Native Remix page unavailable"),
                ));
            };
            return match remix.dispatch(req) {
                D::Deferred(mut poll) => {
                    let stack = self.stack.clone();
                    let request = req.clone();
                    D::Deferred(Box::new(move |cancel| {
                        if cancel {
                            return poll(true);
                        }
                        if stack.visible_child_name().as_deref() != Some("Remix") {
                            poll(true);
                            return Some(request.error_response(request.error(
                                Error::SessionConflict,
                                "GUI changed page before Remix frame acceptance",
                            )));
                        }
                        poll(false)
                    }))
                }
                immediate => immediate,
            };
        }
        if matches!(
            req.operation,
            Op::LibraryCatalog
                | Op::LibraryStatus
                | Op::LibraryPlayback
                | Op::ApplicationSelectRig
                | Op::ApplicationVariationCatalog
                | Op::ApplicationSelectVariation
        ) && self.page() == "Explore"
        {
            match self.explore.dispatch(req, self.observations.clone()) {
                D::Deferred(mut poll) => {
                    let stack = self.stack.clone();
                    let request = req.clone();
                    D::Deferred(Box::new(move |cancel| {
                        if cancel {
                            return poll(true);
                        }
                        if stack.visible_child_name().as_deref() != Some("Explore") {
                            poll(true);
                            return Some(request.error_response(request.error(
                                Error::SessionConflict,
                                "GUI changed pages before frame acceptance",
                            )));
                        }
                        poll(false)
                    }))
                }
                immediate => immediate,
            }
        } else {
            D::Immediate(self.dispatch(req))
        }
    }
    pub fn dispatch(&self, req: &AuthoringRequest) -> AuthoringResponse {
        let result = match req.operation {
            Op::ApplicationSetPage => {
                if self.observations.interacting(&self.page()) {
                    return req.error_response(req.error(
                        Error::SessionConflict,
                        "Finish the active pointer edit before navigating",
                    ));
                }
                if let Some(i) = req.payload["page"]
                    .as_str()
                    .and_then(|k| PAGE_KEYS.iter().position(|v| *v == k))
                {
                    if let Some(b) = self.tabs.borrow().get(i).cloned() {
                        // Exactly the same actual navigation button and
                        // callback as the owner. GTK retains all five pages'
                        // draft state when switching.
                        let changed = self.page() != PAGE_NAMES[i];
                        b.emit_clicked();
                        Ok(
                            json!({"page":PAGE_KEYS[i],"navigation_pending":changed || self.observations.get(PAGE_NAMES[i]).is_none()}),
                        )
                    } else {
                        Err(Error::RigUnavailable)
                    }
                } else {
                    Err(Error::BadRequest)
                }
            }
            Op::RigCatalogGet => self.rig_catalog(),
            Op::ViewportState => self.viewport_state(),
            Op::ViewportSet => self.viewport_set(&req.payload),
            _ => Err(Error::UnknownOperation),
        };
        match result {
            Ok(data) => req.success_response(data),
            Err(code) => req.error_response(req.error(
                code,
                match code {
                    Error::UnknownOperation => {
                        "This operation is not yet attached to the native page authority"
                    }
                    Error::RigUnavailable => "No actual accepted viewport/frame for this page",
                    Error::StaleRevision => {
                        "Read the current viewport state before applying changes"
                    }
                    Error::SessionConflict => "Finish the active pointer interaction first",
                    Error::BadRequest => "Invalid native operation payload",
                    _ => "Native page operation refused",
                },
            )),
        }
    }
}


#[cfg(test)]
mod viewport_plan_tests {
    use super::*;
    #[test]
    fn exact_camera_plan_validates_both_coordinates_and_orbit_poles() {
        let next = crate::settings::SceneSettings::default();
        let camera = viewport_camera_plan(
            &json!({"camera_position":[1,4,3],"camera_target":[1,2,3]}),
            0.7, 4., next,
        ).unwrap().unwrap();
        assert_eq!(camera.target, [1.,2.,3.]);
        assert_eq!(camera.yaw, 0.7);
        assert_eq!(camera.pitch, std::f32::consts::FRAC_PI_2);
        assert_eq!(camera.zoom, 0.5);
        for p in [
            json!({"camera_position":[0,1,2]}),
            json!({"camera_position":[0,1],"camera_target":[0,0,0]}),
            json!({"camera_position":[0,0,0],"camera_target":[0,0,0]}),
            json!({"camera_position":[0,31,0],"camera_target":[0,0,0]}),
            json!({"camera_position":[0,1001,0],"camera_target":[0,999,0]}),
        ] { assert!(viewport_camera_plan(&p, 0., 4., next).is_err()); }
        let rotating = crate::settings::SceneSettings { turntable: 1., ..next };
        assert!(viewport_camera_plan(&json!({"camera_position":[0,1,0],"camera_target":[0,0,0]}),0.,4.,rotating).is_err());
        assert!(viewport_camera_plan(&json!({}),0.,4.,rotating).unwrap().is_none());
        assert!(viewport_overlay_plan(&json!({"wireframe":"true"}),true,false).is_err());
        assert_eq!(viewport_overlay_plan(&json!({"wireframe":true}),false,false).unwrap(), (false,true));
    }
}
