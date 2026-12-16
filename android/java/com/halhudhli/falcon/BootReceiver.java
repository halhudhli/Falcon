package com.halhudhli.falcon;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.util.Log;

/** Alarms do not survive a reboot or an app update; re-arm the
 *  stored episode-alert plan from prefs. Exported for the system
 *  broadcasts only - re-arming is harmless if triggered spuriously. */
public final class BootReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        String action = intent.getAction();
        if (Intent.ACTION_BOOT_COMPLETED.equals(action)
                || Intent.ACTION_MY_PACKAGE_REPLACED.equals(action)) {
            Log.i("Falcon", "episode alerts boot rearm");
            EpisodeAlerts.rearm(context);
        }
    }
}
