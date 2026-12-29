// Modified for sdr-rs. See Vendor/NOTICE.txt.
//
//  SDRReceiver.cpp
//  RTL-SDR
//
//  Created by Arved Viehweger on 19.05.26.
//

#include <os/log.h>

#include <DriverKit/IOUserServer.h>
#include <DriverKit/IOLib.h>

#include "SDRReceiver_DEV.h"

kern_return_t
IMPL(SDRReceiver_DEV, Start)
{
    os_log(OS_LOG_DEFAULT, "SDRReceiver_DEV::Start called");

    kern_return_t ret = Start(provider, SUPERDISPATCH);
    if (ret != kIOReturnSuccess) {
        os_log(OS_LOG_DEFAULT, "SDRReceiver_DEV::Start super failed: 0x%x", ret);
        return ret;
    }

    os_log(OS_LOG_DEFAULT, "SDRReceiver_DEV driver started successfully");
    return kIOReturnSuccess;
}
