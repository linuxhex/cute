// Our class for handling NSServices messages.
@interface PanelServicesProvider : NSObject
@end

// Functions implemented in Rust.
id panel_services_provider_custom_url_scheme();
void panel_app_open_urls(id app, id urls);
