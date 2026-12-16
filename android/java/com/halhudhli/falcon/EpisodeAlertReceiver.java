package com.halhudhli.falcon;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** Receives per-episode alarms and the 6-hour periodic check.
 *  Not exported: only Falcon's own PendingIntents can reach it. */
public final class EpisodeAlertReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        if (EpisodeAlerts.ACTION_CHECK.equals(intent.getAction())) {
            EpisodeAlerts.checkDue(context);
        } else {
            EpisodeAlerts.handleEpisode(context,
                    intent.getStringExtra("key"),
                    intent.getStringExtra("typ"),
                    intent.getStringExtra("id"),
                    intent.getStringExtra("name"),
                    intent.getStringExtra("label"));
        }
    }
}
