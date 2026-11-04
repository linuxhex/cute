use crate::error::UserFacingError;
use crate::schema;

#[derive(cynic::QueryVariables, Debug)]
pub struct ListCuteDevImagesVariables {}

#[derive(cynic::QueryFragment, Debug)]
#[cynic(graphql_type = "RootQuery", variables = "ListCuteDevImagesVariables")]
pub struct ListCuteDevImages {
    pub list_cute_dev_images: ListCuteDevImagesResult,
}

#[derive(cynic::QueryFragment, Debug, Clone)]
pub struct ListCuteDevImagesOutput {
    pub images: Vec<ImageTag>,
}

#[derive(cynic::QueryFragment, Debug, Clone)]
pub struct ImageTag {
    pub image: String,
    pub repository: String,
    pub tag: String,
}

#[derive(cynic::InlineFragments, Debug)]
pub enum ListCuteDevImagesResult {
    ListCuteDevImagesOutput(ListCuteDevImagesOutput),
    UserFacingError(UserFacingError),
    #[cynic(fallback)]
    Unknown,
}

crate::client::define_operation! {
    ListCuteDevImages(ListCuteDevImagesVariables) -> ListCuteDevImages;
}
