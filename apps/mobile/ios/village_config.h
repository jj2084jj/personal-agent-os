#import <Foundation/Foundation.h>

static inline NSString *pao_default_village_url(void) {
    NSString *bundleURL = [NSBundle.mainBundle.infoDictionary objectForKey:@"PAOVillageURL"];
    if ([bundleURL isKindOfClass:[NSString class]] && bundleURL.length > 0) {
        return bundleURL;
    }
    return @"http://localhost:7878/village/";
}

#define PAO_DEFAULT_VILLAGE_URL pao_default_village_url()
