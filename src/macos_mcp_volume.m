#import <DiskArbitration/DiskArbitration.h>
#import <Foundation/Foundation.h>

// LaunchServices includes runnable bundles on mounted installer images.
// Check the backing device so an app on an external drive is still eligible.
bool waal_mcp_on_installer_image(NSURL *url) {
    NSNumber *readOnly = nil;
    if (![url getResourceValue:&readOnly forKey:NSURLVolumeIsReadOnlyKey error:nil] || !readOnly.boolValue)
        return false;
    NSURL *volume = nil;
    if (![url getResourceValue:&volume forKey:NSURLVolumeURLKey error:nil] || !volume)
        return false;
    DASessionRef session = DASessionCreate(NULL);
    if (!session) return false;
    DADiskRef disk = DADiskCreateFromVolumePath(NULL, session, (__bridge CFURLRef)volume);
    CFRelease(session);
    if (!disk) return false;
    NSDictionary *description = CFBridgingRelease(DADiskCopyDescription(disk));
    CFRelease(disk);
    return [description[(__bridge NSString *)kDADiskDescriptionDeviceModelKey] isEqual:@"Disk Image"];
}
