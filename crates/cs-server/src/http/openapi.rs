use utoipa::openapi::path::{Parameter, ParameterIn};
use utoipa::openapi::schema::{Object, Type};
use utoipa::openapi::security::{ApiKey, ApiKeyValue, Http, HttpAuthScheme, SecurityScheme};
use utoipa::openapi::OpenApi as OpenApiSpec;
use utoipa::{Modify, OpenApi};

struct SecurityAddon;

impl Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(components) = openapi.components.as_mut() {
            components.add_security_scheme(
                "AgentToken",
                SecurityScheme::Http(Http::new(HttpAuthScheme::Bearer)),
            );
            components.add_security_scheme(
                "ConsoleSession",
                SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::new("cs_session"))),
            );
        }
    }
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Crabscheduler API",
        version = env!("CARGO_PKG_VERSION"),
        description = "HTTP API for task scheduling, executor agents, and administration. Console endpoints use the `cs_session` cookie; agent endpoints use a bearer token. Workspace-scoped routes are listed both at their default-space path and under `/api/v1/workspaces/{workspaceId}`."
    ),
    paths(
        super::health,
        super::security::status,
        super::dashboard::summary,
        super::jobs::list,
        super::jobs::create,
        super::jobs::get_one,
        super::jobs::update,
        super::jobs::remove,
        super::jobs::trigger,
        super::jobs::clone_job,
        super::jobs::schedule_preview,
        super::jobs::runs,
        super::job_groups::list,
        super::job_groups::create,
        super::job_groups::update,
        super::job_groups::remove,
        super::runs::list,
        super::runs::get_one,
        super::runs::remove,
        super::runs::remove_many,
        super::runs::logs,
        super::webhook_deliveries::list,
        super::webhook_deliveries::get_one,
        super::agent_api::register,
        super::agent_api::heartbeat,
        super::agent_api::poll,
        super::agent_api::contact,
        super::agent_api::push_logs,
        super::agent_api::push_run_logs,
        super::agent_api::workspace_ids,
        super::agent_api::submit_result,
        super::console::login,
        super::console::logout,
        super::console::me,
        super::console::workspaces,
        super::list_workspaces,
        super::create_workspace,
        super::console::users,
        super::console::agent_access_options,
        super::console::create,
        super::console::update,
        super::console::remove,
        super::agents::list,
        super::agents::heartbeat_policy,
        super::agents::logs,
        super::agents::unwatch_logs,
        super::logs::list,
        super::logs::node,
        super::agents::update,
        super::agents::retire,
        super::agents::update_capacity,
        super::execution_runtimes::options,
        super::webhook_settings::options,
        super::workflows::list,
        super::workflows::create,
        super::workflows::get_one,
        super::workflows::schedule_preview,
        super::workflows::update,
        super::workflows::set_enabled,
        super::workflows::remove,
        super::workflows::trigger,
        super::workflows::list_runs,
        super::workflows::get_run,
        super::workflows::remove_run,
        super::scripts::list,
        super::scripts::create,
        super::scripts::create_directory,
        super::scripts::get_one,
        super::scripts::update,
        super::scripts::remove,
        super::scripts::remove_directory,
        super::settings::get,
        super::settings::update,
        super::settings::update_log_capture,
        super::settings::update_retention,
        super::settings::update_failure_guard,
        super::settings::get_script_filters,
        super::settings::update_script_filters,
        super::webhook_settings::list,
        super::webhook_settings::save,
        super::webhook_settings::test,
        super::webhook_settings::get_defaults,
        super::webhook_settings::save_defaults,
        super::execution_runtimes::list,
        super::execution_runtimes::save,
        super::script_releases::history,
        super::script_releases::changes,
        super::script_releases::commit,
        super::script_releases::publish,
        super::script_releases::manifest,
        super::script_releases::blob,
    ),
    components(schemas(
        cs_core::api::WorkspaceInfo,
        cs_core::api::CreateWorkspaceRequest,
        cs_core::api::CreateJobRequest,
        cs_core::api::UpdateJobRequest,
        cs_core::api::CloneJobRequest,
        cs_core::api::JobView,
        cs_core::api::JobGroupView,
        cs_core::api::CreateJobGroupRequest,
        cs_core::api::UpdateJobGroupRequest,
        cs_core::model::JobGroup,
        cs_core::api::TriggerJobResponse,
        cs_core::api::JobSchedulePreview,
        cs_core::api::SaveWorkflowRequest,
        cs_core::api::WorkflowView,
        cs_core::api::WorkflowRunPage,
        cs_core::api::TriggerWorkflowResponse,
        cs_core::model::Job,
        cs_core::model::JobExecution,
        cs_core::model::JobRetryPolicy,
        cs_core::model::RetryBackoff,
        cs_core::model::JobNotification,
        cs_core::model::WebhookDefaults,
        cs_core::model::NotificationEvent,
        cs_core::model::JobExecutionMode,
        cs_core::model::ScheduleKind,
        cs_core::model::JobRun,
        cs_core::model::WebhookDeliverySummary,
        cs_core::model::WebhookDeliveryDetail,
        cs_core::model::WebhookDeliveryOutcome,
        cs_core::model::DisableReason,
        cs_core::model::RunStatus,
        cs_core::model::TriggerKind,
        cs_core::model::Workflow,
        cs_core::model::WorkflowStep,
        cs_core::model::WorkflowRun,
        cs_core::model::WorkflowRunStatus,
        cs_core::model::WorkflowRunStep,
        cs_core::api::Page<cs_core::model::JobRun>,
        cs_core::api::DashboardSummary,
        cs_core::api::AgentRegisterRequest,
        cs_core::api::AgentRegisterResponse,
        cs_core::api::HeartbeatRequest,
        cs_core::api::HeartbeatResponse,
        cs_core::api::PollRequest,
        cs_core::api::PollResponse,
        cs_core::api::AgentContactRequest,
        cs_core::api::AgentContactResponse,
        cs_core::api::TaskResultRequest,
        cs_core::api::AgentOverview,
        cs_core::api::AgentAccessOption,
        cs_core::api::AgentAccessOptions,
        cs_core::api::AgentLabelGrant,
        cs_core::model::Agent,
        cs_core::api::AgentHeartbeatPolicy,
        cs_core::api::ExecutionRuntime,
        cs_core::api::ExecutionRuntimeOption,
        cs_core::api::UpdateAgentRequest,
        crate::webhooks::Webhook,
        super::webhook_settings::WebhookInput,
        super::webhook_settings::WebhookTestRequest,
        super::console::Credentials,
        super::console::UserCreate,
        super::console::UserUpdate,
        super::settings::LogCaptureUpdate,
        super::settings::FailureGuardUpdate,
        super::script_releases::PublishRequest,
        cs_core::api::ConsoleUser,
        cs_core::release::ReleaseManifest,
        cs_core::release::GitVersion,
        cs_core::release::Publication,
        cs_core::release::ReleasedScript,
        cs_core::release::ReleaseFile,
        cs_core::api::ScriptListResponse,
        cs_core::api::ScriptPath,
        cs_core::api::ScriptDetail,
        cs_core::api::UpdateScriptRequest,
        cs_core::api::RuntimeSettings,
        cs_core::api::LogCapturePolicy,
        cs_core::api::RetentionPolicy,
        cs_core::api::ScriptFilters,
        cs_core::api::DeleteRunsRequest,
        cs_core::api::DeleteRunsResult,
        super::settings::ScriptFiltersUpdate,
        super::script_releases::ReleaseOverview,
        cs_core::api::ScriptChanges,
        cs_core::api::ScriptCommitRequest
    )),
    modifiers(&SecurityAddon),
    tags(
        (name = "Console", description = "Console session and workspace APIs"),
        (name = "Jobs", description = "Job scheduling and execution APIs"),
        (name = "Agents", description = "Executor agent protocol and status APIs"),
        (name = "Scripts", description = "Script files and release management"),
        (name = "Settings", description = "Administrator settings")
    )
)]
pub(super) struct ApiDoc;

/// Add the workspace-prefixed aliases served by `scoped_api` to the generated spec.
pub(super) fn document() -> OpenApiSpec {
    let mut document = ApiDoc::openapi();
    let workspace_routes = [
        "/dashboard/",
        "/jobs",
        "/job-groups",
        "/execution-runtimes",
        "/webhooks",
        "/runs",
        "/webhook-deliveries",
        "/scripts",
        "/script-directories",
        "/agents",
        "/script-releases",
        "/script-commits",
        "/agent/script-releases/",
    ];
    let aliases: Vec<_> = document
        .paths
        .paths
        .iter()
        .filter(|(path, _)| {
            path.strip_prefix("/api/v1").is_some_and(|suffix| {
                workspace_routes
                    .iter()
                    .any(|route| suffix.starts_with(route))
            })
        })
        .map(|(path, item)| {
            let suffix = path.strip_prefix("/api/v1").expect("filtered API path");
            let mut item = item.clone();
            let mut workspace_id = Parameter::new("workspaceId");
            workspace_id.parameter_in = ParameterIn::Path;
            workspace_id.description = Some("Stable workspace identifier".into());
            workspace_id.schema = Some(Object::with_type(Type::String).into());
            item.parameters
                .get_or_insert_with(Vec::new)
                .push(workspace_id);
            (format!("/api/v1/workspaces/{{workspaceId}}{suffix}"), item)
        })
        .collect();
    for (path, item) in aliases {
        document.paths.paths.insert(path, item);
    }
    document
}
