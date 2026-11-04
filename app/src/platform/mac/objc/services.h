// Our class for handling NSServices messages.
@interface CuteServicesProvider : NSObject
@end

// Functions implemented in Rust.
id cute_services_provider_custom_url_scheme();
void cute_app_open_urls(id app, id urls);
