//! OpenAPI specification (served as Swagger UI under `/docs`).

use utoipa::OpenApi;
use utoipa::openapi::RefOr;
use utoipa::openapi::schema::{ObjectBuilder, Type};

use crate::{errors, handlers};

#[derive(OpenApi)]
#[openapi(
    paths(
        handlers::health_check,
        handlers::lk_rosenheim_handler,
        handlers::districts_handler,
        handlers::rosenheim_handler,
        handlers::zones_handler,
    ),
    components(
        schemas(
            handlers::HealthResponse,
            errors::ErrorDetail,
        )
    ),
    info(
        title = "Blaue Tonne API",
        // version omitted: utoipa defaults it to CARGO_PKG_VERSION
        description = "Altpapier (Blaue Tonne) collection dates for Landkreis and Stadt Rosenheim",
        contact(
            name = "Source Code",
            url = "https://gitlab.stkn.org/felix/blaue_tonne_rust"
        ),
        license(
            name = "MIT",
            identifier = "MIT"
        )
    )
)]
pub struct ApiDoc;

impl ApiDoc {
    /// The spec with `district` and `zone` narrowed to the names actually
    /// indexed, so Swagger UI's "Try it out" offers them as a dropdown instead
    /// of a free text field.
    ///
    /// The lists are the indexes', built from the plans at startup — not
    /// constants that could fall out of step with them. A name that reaches
    /// this schema is one the service can answer. The parameters' descriptions
    /// and everything else about the operations are left alone.
    pub fn with_indexed_names(
        districts: Vec<String>,
        zones: Vec<String>,
    ) -> utoipa::openapi::OpenApi {
        let mut doc = Self::openapi();
        restrict_to(&mut doc, handlers::LK_DATES_PATH, "district", districts);
        restrict_to(&mut doc, handlers::STADT_DATES_PATH, "zone", zones);
        doc
    }
}

/// Replace the schema of `parameter` on `GET path` with a string `enum` of `values`.
fn restrict_to(
    doc: &mut utoipa::openapi::OpenApi,
    path: &str,
    parameter: &str,
    values: Vec<String>,
) {
    // An empty index cannot start a server (`build_index` fails first), so
    // this only guards a doc built by hand: an empty `enum` would be a
    // parameter no value satisfies.
    if values.is_empty() {
        return;
    }

    if let Some(param) = doc
        .paths
        .paths
        .get_mut(path)
        .and_then(|item| item.get.as_mut())
        .and_then(|operation| operation.parameters.as_mut())
        .and_then(|parameters| {
            parameters.iter_mut().find_map(|p| match p {
                RefOr::T(p) if p.name == parameter => Some(p),
                _ => None,
            })
        })
    {
        param.schema = Some(
            ObjectBuilder::new()
                .schema_type(Type::String)
                .enum_values(Some(values))
                .into(),
        );
    }
}
