use crate::error::UserFacingError;
use crate::schema;

#[derive(cynic::QueryVariables, Debug)]
pub struct ListPanelDevImagesVariables {}

#[derive(cynic::QueryFragment, Debug)]
#[cynic(graphql_type = "RootQuery", variables = "ListPanelDevImagesVariables")]
pub struct ListPanelDevImages {
    pub list_panel_dev_images: ListPanelDevImagesResult,
}

#[derive(cynic::QueryFragment, Debug, Clone)]
pub struct ListPanelDevImagesOutput {
    pub images: Vec<ImageTag>,
}

#[derive(cynic::QueryFragment, Debug, Clone)]
pub struct ImageTag {
    pub image: String,
    pub repository: String,
    pub tag: String,
}

#[derive(cynic::InlineFragments, Debug)]
pub enum ListPanelDevImagesResult {
    ListPanelDevImagesOutput(ListPanelDevImagesOutput),
    UserFacingError(UserFacingError),
    #[cynic(fallback)]
    Unknown,
}

crate::client::define_operation! {
    ListPanelDevImages(ListPanelDevImagesVariables) -> ListPanelDevImages;
}
