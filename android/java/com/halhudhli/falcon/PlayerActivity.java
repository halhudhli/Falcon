package com.halhudhli.falcon;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.ClipDrawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.LayerDrawable;
import android.util.Rational;
import android.app.PictureInPictureParams;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.util.AttributeSet;
import android.util.Log;
import android.view.Gravity;
import android.view.SurfaceHolder;
import android.view.View;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.SeekBar;
import android.widget.TextView;
import android.widget.Toast;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;

import is.xyz.mpv.BaseMPVView;
import is.xyz.mpv.MPV;
import is.xyz.mpv.MPVNode;

/**
 * Thin Java player shell around libmpv. Behaviour copied from the Mawj
 * player reference (mawj-player-reference.md, Mawj commit 28fa0ca):
 * one thread for every mpv call, a released flag checked before each
 * call, a generation number that drops stale-source events, headers
 * always before loadfile (User-Agent alone in user-agent, commas in
 * values escaped, Range dropped, previous headers cleared), observed
 * properties instead of polling, error/retry/sources inside the
 * player, credentialed-link refresh once, last-link cache, loading
 * stages with network speed, in-player source switching at the same
 * position, and the sync_file fence guard.
 *
 * Decoding path stays the owner's switch: default vo=mediacodec_embed
 * + hwdec=mediacodec, legacy_vo gives vo=gpu + hwdec=mediacodec-copy.
 * Mawj uses gpu-next + mediacodec-copy; which path is safe on the
 * MagicPad 3 is settled by the owner's tablet test, not here.
 *
 * Extras: url, title, headers ("Key: Value" lines), subtitles (one
 * URL per line, Arabic first), start (seconds), legacy_vo, meta,
 * sources (JSON array of alternate sources for in-player switching).
 */
public class PlayerActivity extends Activity {
    private static final String TAG = "FalconPlayer";
    private static final String DEFAULT_UA = "Falcon/2.0 (Android tablet; Rust)";

    // Mawj §11.2: one thread for every mpv call, released checked first.
    private final ExecutorService mpvThread = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "FalconMpv");
        t.setDaemon(true);
        return t;
    });
    private final AtomicBoolean released = new AtomicBoolean(false);
    // Mawj §2.4: generation drops events from the previous source.
    private final AtomicInteger generation = new AtomicInteger(0);
    private volatile long currentEntryId = -1;
    private volatile boolean switchPending;

    private FrameLayout root;
    private TextView status;
    private LinearLayout errorBar;
    private FalconMpvView mpvView;
    private volatile boolean surfaceReady;
    private volatile boolean userStopped;
    private volatile boolean userPaused;
    private String url = "";
    private String title = "Falcon";
    private String headers = "";
    private String subtitles = "";
    private boolean legacyVo;
    private double startSecs;
    private String meta = "";
    private final List<AltSource> altSources = new ArrayList<>();
    private String currentAddon = "";
    private String currentBinge = "";
    // SponsorBlock segments from Rust: meta = "sponsor\tstart-end,..."
    private final List<double[]> sponsorSegs = new ArrayList<>();
    private long lastSkipAt;

    // Snapshot from observed properties (Mawj §2.2), never polling.
    private volatile double snapPos;
    private volatile double snapDur;
    private volatile boolean snapPaused;
    private volatile boolean snapCache;
    private volatile double snapCachePct = -1;
    private volatile double snapCacheSpeed;
    private volatile boolean snapEof;
    private volatile boolean sawProgress;
    private volatile double pendingResume = -1;
    private volatile boolean initialSeekApplied;
    private volatile String loadedKey = "";
    private volatile boolean credentialRefreshTried;
    private volatile boolean softwareForced;
    private volatile long loadIssuedAt;
    private volatile boolean errorShown;

    private LinearLayout bottomBar;
    private LinearLayout topBar;
    private LinearLayout centerBar;
    private TextView playPauseBtn;
    private TextView speedBtn;
    private TextView aspectBtn;
    private TextView endsLabel;
    private TextView lockBtn;
    private boolean controlsLocked;
    private int aspectMode;
    private SeekBar seekBar;
    private TextView timeLabel;
    private final Handler uiHandler = new Handler(Looper.getMainLooper());
    private boolean controlsShown = true;
    private boolean userSeeking;
    private long lastTapAt;
    private float lastTapX;
    private int sleepMins;
    private long sleepDeadline;
    private long lastUiUpdate;
    private long lastProgressSave;
    private final Runnable hideControls = () -> setControlsVisible(false);
    private AudioManager audioManager;
    private AudioFocusRequest focusRequest;
    private MPV.EventObserver observer;
    private MPV.LogObserver logObserver;


    /** Player settings (Mawj reference §12), parsed from the
     *  psettings JSON extra Rust sends on every launch. Defaults
     *  here match Rust so a bare intent launch behaves the same. */
    static class Ps {
        boolean oldShape, privateViewing, sendSubsExternal, sendSkipExternal;
        boolean loadingUi = true, loadingStages = true, pauseDetails = true;
        boolean contentWarnings = true, movieRecommendations = true;
        boolean miniPlayer = true, seekThumbnails = true;
        boolean touchGestures = true, swipeSeek = true, holdSpeed = true;
        double holdSpeedValue = 2.0;
        int skipBack = 10, skipForward = 10;
        String playerType = "internal", externalApp = "default";
        String audioLang = "ar", audioLang2 = "none";
        String subLang = "ar", subLang2 = "none";
        boolean stripSdh, forcedSubs, preferredOnly;
        boolean subOnRewind = true, subOnMute = true;
        int subSizeSp = 18, subBottom = 20;
        boolean subBold;
        String subFont = "sans", subColor = "white", subBack = "transparent";
        boolean subOutline = true;
        String subOutlineColor = "black";
        boolean subShadow;
        int subShadowStrength = 2;
        boolean libassAss = true, libassMpv = true;
        String libassMode = "auto";
        boolean reuseLastLink = true;
        String engine = "auto", renderer = "embed";
        boolean hwdec = true, yuv420p;
        boolean customBuffer;
        int bufMin = 50, bufMax = 50, bufStart = 3, bufStall = 5;
        int bufBack = 10, bufTarget = 256;
        String diskCache = "off";
        int diskCacheSize = 512;
        boolean skipIntro = true;
        String autoSkip = "all";
        String warn = "";

        static Ps parse(String json) {
            Ps ps = new Ps();
            if (json == null || json.isEmpty()) return ps;
            try {
                JSONObject o = new JSONObject(json);
                ps.oldShape = o.optBoolean("old_shape", ps.oldShape);
                ps.loadingUi = o.optBoolean("loading_ui", ps.loadingUi);
                ps.loadingStages = o.optBoolean("loading_stages", ps.loadingStages);
                ps.pauseDetails = o.optBoolean("pause_details", ps.pauseDetails);
                ps.contentWarnings = o.optBoolean("content_warnings", ps.contentWarnings);
                ps.movieRecommendations = o.optBoolean("movie_recommendations", ps.movieRecommendations);
                ps.miniPlayer = o.optBoolean("mini_player", ps.miniPlayer);
                ps.privateViewing = o.optBoolean("private_viewing", ps.privateViewing);
                ps.playerType = o.optString("player_type", ps.playerType);
                ps.externalApp = o.optString("external_app", ps.externalApp);
                ps.sendSubsExternal = o.optBoolean("send_subs_external", ps.sendSubsExternal);
                ps.sendSkipExternal = o.optBoolean("send_skip_external", ps.sendSkipExternal);
                ps.seekThumbnails = o.optBoolean("seek_thumbnails", ps.seekThumbnails);
                ps.touchGestures = o.optBoolean("touch_gestures", ps.touchGestures);
                ps.swipeSeek = o.optBoolean("swipe_seek", ps.swipeSeek);
                ps.holdSpeed = o.optBoolean("hold_speed", ps.holdSpeed);
                ps.holdSpeedValue = o.optDouble("hold_speed_value", ps.holdSpeedValue);
                ps.skipBack = o.optInt("skip_back", ps.skipBack);
                ps.skipForward = o.optInt("skip_forward", ps.skipForward);
                ps.audioLang = o.optString("audio_lang", ps.audioLang);
                ps.audioLang2 = o.optString("audio_lang2", ps.audioLang2);
                ps.subLang = o.optString("sub_lang", ps.subLang);
                ps.subLang2 = o.optString("sub_lang2", ps.subLang2);
                ps.stripSdh = o.optBoolean("strip_sdh", ps.stripSdh);
                ps.forcedSubs = o.optBoolean("forced_subs", ps.forcedSubs);
                ps.preferredOnly = o.optBoolean("preferred_only", ps.preferredOnly);
                ps.subOnRewind = o.optBoolean("sub_on_rewind", ps.subOnRewind);
                ps.subOnMute = o.optBoolean("sub_on_mute", ps.subOnMute);
                ps.subSizeSp = o.optInt("sub_size_sp", ps.subSizeSp);
                ps.subBottom = o.optInt("sub_bottom", ps.subBottom);
                ps.subBold = o.optBoolean("sub_bold", ps.subBold);
                ps.subFont = o.optString("sub_font", ps.subFont);
                ps.subColor = o.optString("sub_color", ps.subColor);
                ps.subBack = o.optString("sub_back", ps.subBack);
                ps.subOutline = o.optBoolean("sub_outline", ps.subOutline);
                ps.subOutlineColor = o.optString("sub_outline_color", ps.subOutlineColor);
                ps.subShadow = o.optBoolean("sub_shadow", ps.subShadow);
                ps.subShadowStrength = o.optInt("sub_shadow_strength", ps.subShadowStrength);
                ps.libassAss = o.optBoolean("libass_ass", ps.libassAss);
                ps.libassMode = o.optString("libass_mode", ps.libassMode);
                ps.libassMpv = o.optBoolean("libass_mpv", ps.libassMpv);
                ps.reuseLastLink = o.optBoolean("reuse_last_link", ps.reuseLastLink);
                ps.engine = o.optString("engine", ps.engine);
                ps.renderer = o.optString("renderer", ps.renderer);
                ps.hwdec = o.optBoolean("hwdec", ps.hwdec);
                ps.yuv420p = o.optBoolean("yuv420p", ps.yuv420p);
                ps.customBuffer = o.optBoolean("custom_buffer", ps.customBuffer);
                ps.bufMin = o.optInt("buf_min", ps.bufMin);
                ps.bufMax = o.optInt("buf_max", ps.bufMax);
                ps.bufStart = o.optInt("buf_start", ps.bufStart);
                ps.bufStall = o.optInt("buf_stall", ps.bufStall);
                ps.bufBack = o.optInt("buf_back", ps.bufBack);
                ps.bufTarget = o.optInt("buf_target", ps.bufTarget);
                ps.diskCache = o.optString("disk_cache", ps.diskCache);
                ps.diskCacheSize = o.optInt("disk_cache_size", ps.diskCacheSize);
                ps.skipIntro = o.optBoolean("skip_intro", ps.skipIntro);
                ps.autoSkip = o.optString("auto_skip", ps.autoSkip);
                ps.warn = o.optString("_warn", "");
            } catch (Throwable ignored) {
            }
            return ps;
        }

        String slang() { return langList(subLang, subLang2); }
        String alang() { return langList(audioLang, audioLang2); }
        private static String langList(String a, String b) {
            StringBuilder sb = new StringBuilder();
            for (String code : new String[]{a, b}) {
                if (code == null || code.isEmpty() || "none".equals(code)) continue;
                if (sb.length() > 0) sb.append(',');
                sb.append(code);
                if ("ar".equals(code)) sb.append(",ara,arabic");
                if ("en".equals(code)) sb.append(",eng");
            }
            // «تلقائي» keeps the Arabic-first behaviour.
            return sb.length() == 0 ? "ar,ara,arabic,en,eng" : sb.toString();
        }
    }

    private Ps ps = new Ps();
    private boolean muted;
    private double speedBeforeHold = -1;
    private double subWatermark = -1;
    private String sponsorToastKey = "";

    private static class AltSource {
        String label = "";
        String url = "";
        String headers = "";
        String addon = "";
        String binge = "";
    }

    public static class FalconMpvView extends BaseMPVView {
        private final boolean legacyVo;
        private final String fontsDir;
        private final Ps ps;
        private final String cacheDirPath;

        public FalconMpvView(android.content.Context context, AttributeSet attrs,
                             boolean legacyVo, String fontsDir, Ps ps,
                             String cacheDirPath) {
            super(context, attrs);
            this.legacyVo = legacyVo;
            this.fontsDir = fontsDir;
            this.ps = ps;
            this.cacheDirPath = cacheDirPath;
        }

        @Override
        public void initOptions() {
            MPV mpv = getMpv();
            // Renderer + hwdec settings (§12.7); the embed path is
            // the owner's default, gpu/gpu-next use mediacodec-copy.
            if (!ps.hwdec) {
                mpv.setOptionString("hwdec", "no");
            } else if (legacyVo) {
                mpv.setOptionString("hwdec", "mediacodec-copy");
            } else {
                mpv.setOptionString("hwdec", "mediacodec");
            }
            if ("gpu-next".equals(ps.renderer)) {
                mpv.setOptionString("vo", "gpu-next");
                mpv.setOptionString("gpu-context", "android");
            } else if (legacyVo) {
                mpv.setOptionString("vo", "gpu");
                mpv.setOptionString("gpu-context", "android");
            } else {
                mpv.setOptionString("vo", "mediacodec_embed");
            }
            if (ps.yuv420p) mpv.setOptionString("vf", "format=yuv420p");
            // Mawj initOptions verbatim (reference §2.2).
            mpv.setOptionString("profile", "fast");
            mpv.setOptionString("sub-codepage", "cp1256"); // no "+"
            mpv.setOptionString("msg-level", "all=warn");
            mpv.setOptionString("tls-verify", "yes");
            mpv.setOptionString("demuxer-lavf-o",
                    "protocol_whitelist=[file,crypto,data,http,https,tcp,tls]");
            // Custom buffer (§12.7) maps onto mpv demuxer cache.
            if (ps.customBuffer) {
                mpv.setOptionString("demuxer-max-bytes", ps.bufTarget + "MiB");
                mpv.setOptionString("demuxer-max-back-bytes",
                        Math.max(10, ps.bufTarget / 4) + "MiB");
                mpv.setOptionString("demuxer-readahead-secs",
                        String.valueOf(Math.max(ps.bufMin, ps.bufMax)));
                mpv.setOptionString("cache-pause-wait", String.valueOf(ps.bufStart));
                mpv.setOptionString("cache-pause-initial", "yes");
            } else {
                mpv.setOptionString("demuxer-max-bytes", "150MiB");
                mpv.setOptionString("demuxer-max-back-bytes", "50MiB");
            }
            if (!"off".equals(ps.diskCache) && !cacheDirPath.isEmpty()) {
                mpv.setOptionString("cache-on-disk", "yes");
                mpv.setOptionString("cache-dir", cacheDirPath);
                if ("manual".equals(ps.diskCache)) {
                    mpv.setOptionString("demuxer-max-bytes", ps.diskCacheSize + "MiB");
                }
            }
            mpv.setOptionString("vd-lavc-film-grain", "cpu");
            mpv.setOptionString("demuxer-lavf-probesize", "1048576");
            mpv.setOptionString("demuxer-lavf-analyzeduration", "1");
            mpv.setOptionString("cache", "yes");
            if (!ps.customBuffer) {
                mpv.setOptionString("demuxer-readahead-secs", "30");
                mpv.setOptionString("cache-pause-wait", "2");
            }
            mpv.setOptionString("network-timeout", "30");
            if (!fontsDir.isEmpty()) mpv.setOptionString("sub-fonts-dir", fontsDir);
            mpv.setOptionString("keep-open", "yes");
            mpv.setOptionString("input-default-bindings", "yes");
            mpv.setOptionString("audio-fallback-to-null", "yes");
            mpv.setOptionString("sub-auto", "fuzzy");
            mpv.setOptionString("slang", ps.slang());
            mpv.setOptionString("alang", ps.alang());
            mpv.setOptionString("user-agent", DEFAULT_UA);
            Log.i(TAG, "mpv options mawj profile=fast cp1256 keep-open readahead=30");
        }

        @Override
        public void postInitOptions() {
        }

        @Override
        public void observeProperties() {
            MPV mpv = getMpv();
            int flag = MPV.mpvFormat.MPV_FORMAT_FLAG;
            int dbl = MPV.mpvFormat.MPV_FORMAT_DOUBLE;
            int str = MPV.mpvFormat.MPV_FORMAT_STRING;
            int node = MPV.mpvFormat.MPV_FORMAT_NODE;
            String[][] props = {
                    {"pause", "f"}, {"paused-for-cache", "f"}, {"core-idle", "f"},
                    {"eof-reached", "f"}, {"seeking", "f"},
                    {"cache-buffering-state", "d"}, {"duration", "d"},
                    {"time-pos", "d"}, {"demuxer-cache-time", "d"},
                    {"cache-speed", "d"}, {"speed", "d"},
                    {"video-params/w", "d"}, {"video-params/h", "d"},
                    {"track-list", "n"}, {"video-codec", "s"},
                    {"audio-codec", "s"}, {"hwdec-current", "s"},
            };
            for (String[] p : props) {
                int fmt = "f".equals(p[1]) ? flag : "d".equals(p[1]) ? dbl
                        : "n".equals(p[1]) ? node : str;
                try {
                    mpv.observeProperty(p[0], fmt);
                } catch (Throwable ignored) {
                }
            }
            Log.i(TAG, "mpv observeProperties=" + props.length + " no-polling");
        }
    }

    /** Every mpv call goes through here (Mawj executeMpv). */
    private void executeMpv(Runnable r) {
        if (released.get()) return;
        try {
            mpvThread.execute(() -> {
                if (released.get() || mpvView == null) return;
                try {
                    r.run();
                } catch (Throwable t) {
                    Log.w(TAG, "mpv call failed: " + t.getClass().getSimpleName());
                }
            });
        } catch (Throwable ignored) {
        }
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        url = orEmpty(getIntent().getStringExtra("url"));
        title = orEmpty(getIntent().getStringExtra("title"));
        if (title.isEmpty()) title = "Falcon";
        headers = orEmpty(getIntent().getStringExtra("headers"));
        subtitles = orEmpty(getIntent().getStringExtra("subtitles"));
        meta = orEmpty(getIntent().getStringExtra("meta"));
        parseSponsor(meta);
        parseAltSources(orEmpty(getIntent().getStringExtra("sources")));
        String[] metaParts = meta.split("\t", -1);
        if (metaParts.length >= 4) currentBinge = metaParts[3];
        ps = Ps.parse(orEmpty(getIntent().getStringExtra("psettings")));
        legacyVo = !"embed".equals(ps.renderer)
                || getIntent().getBooleanExtra("legacy_vo", false)
                && "embed".equals(ps.renderer)
                && orEmpty(getIntent().getStringExtra("psettings")).isEmpty();
        Log.i(TAG, "player settings applied engine=" + ps.engine
                + " renderer=" + ps.renderer + " hwdec=" + ps.hwdec
                + " skip=" + ps.skipBack + "/" + ps.skipForward
                + " private=" + ps.privateViewing);
        startSecs = getIntent().getDoubleExtra("start", 0);
        if ("external".equals(ps.playerType) && !url.isEmpty()) {
            launchExternalPlayer();
            finish();
            return;
        }
        if ("exoplayer".equals(ps.engine)) {
            Toast.makeText(this,
                    "ExoPlayer غير مدمج بعد — يُشغَّل بـ libmpv",
                    Toast.LENGTH_LONG).show();
        }
        if (ps.contentWarnings && !ps.warn.isEmpty()) {
            Toast.makeText(this, ps.warn, Toast.LENGTH_LONG).show();
        }
        pendingResume = startSecs > 1 ? startSecs : -1;

        root = new FrameLayout(this);
        root.setBackgroundColor(Color.BLACK);
        root.setLayoutDirection(View.LAYOUT_DIRECTION_RTL);
        status = new TextView(this);
        status.setTextColor(Color.rgb(245, 217, 168));
        status.setTextSize(19);
        status.setGravity(Gravity.CENTER);
        status.setText(loadingText("يُفتح البث…"));
        status.setVisibility(ps.loadingUi ? View.VISIBLE : View.GONE);
        root.addView(status, matchParent());
        setContentView(root);
        buildPlayerChrome();

        // Mawj ErrorModal: retry + sources, inside the player (§9.1).
        errorBar = new LinearLayout(this);
        errorBar.setOrientation(LinearLayout.HORIZONTAL);
        errorBar.setGravity(Gravity.CENTER);
        errorBar.addView(capsuleButton("إعادة المحاولة", v -> retry()));
        errorBar.addView(capsuleButton("المصادر", v -> showSourcesDialog()));
        FrameLayout.LayoutParams ep = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT,
                FrameLayout.LayoutParams.WRAP_CONTENT);
        ep.gravity = Gravity.CENTER;
        ep.setMargins(dp(24), dp(180), dp(24), dp(24));
        errorBar.setLayoutParams(ep);
        errorBar.setVisibility(View.GONE);
        root.addView(errorBar);
        showControls();
        Log.i(TAG, "player controls ready seekbar track-dialog sleep-timer autohide"
                + " retry sources mawj-shape alt-sources=" + altSources.size());

        requestAudioFocus();
        if (!startMpv()) {
            showError("تعذّر بدء المشغّل.", -1);
        }
        startFdMonitor();
        startStallWatchdog();
    }


    private String loadingText(String stage) {
        return (ps.loadingStages ? stage : "يُحمَّل…") + "\n" + title;
    }

    private void showLoading(String stage) {
        if (!ps.loadingUi) {
            status.setVisibility(View.GONE);
            return;
        }
        status.setVisibility(View.VISIBLE);
        status.setText(loadingText(stage));
    }

    /** External player (§12.1): ACTION_VIEW, subtitles and skip
     *  times forwarded only when their switches are on. */
    private void launchExternalPlayer() {
        try {
            android.content.Intent intent = new android.content.Intent(
                    android.content.Intent.ACTION_VIEW);
            intent.setDataAndType(android.net.Uri.parse(url), "video/*");
            if ("vlc".equals(ps.externalApp)) {
                intent.setPackage("org.videolan.vlc");
            } else if ("mx".equals(ps.externalApp)) {
                intent.setPackage("com.mxtech.videoplayer.ad");
            }
            if (ps.sendSubsExternal && !subtitles.isEmpty()) {
                intent.putExtra("subs", subtitles.split("\n")[0]);
                intent.putExtra("subtitles_location", subtitles.split("\n")[0]);
            }
            if (ps.sendSkipExternal && !sponsorSegs.isEmpty()) {
                intent.putExtra("skip_start", sponsorSegs.get(0)[0]);
                intent.putExtra("skip_end", sponsorSegs.get(0)[1]);
            }
            if (startSecs > 1) intent.putExtra("position", (int) (startSecs * 1000));
            startActivity(intent);
            Log.i(TAG, "player external launch app=" + ps.externalApp);
        } catch (Throwable t) {
            Toast.makeText(this, "تعذّر فتح المشغّل الخارجي",
                    Toast.LENGTH_LONG).show();
            Log.w(TAG, "player external launch failed");
        }
    }

    /** Subtitle style (§12.3 + §4.6 mapping). mpv thread only. */
    private void applySubStyleNow() {
        MPV mpv = mpvView.getMpv();
        double size = Math.max(36, Math.min(122, ps.subSizeSp * 55.0 / 18.0));
        mpv.setPropertyDouble("sub-font-size", size);
        mpv.setPropertyDouble("sub-pos",
                Math.max(0, Math.min(100, 100 - ps.subBottom / 10.0)));
        mpv.setPropertyString("sub-bold", ps.subBold ? "yes" : "no");
        mpv.setPropertyString("sub-font",
                "serif".equals(ps.subFont) ? "serif"
                        : "mono".equals(ps.subFont) ? "monospace" : "sans-serif");
        mpv.setPropertyString("sub-color", colorHex(ps.subColor));
        mpv.setPropertyString("sub-back-color",
                "black".equals(ps.subBack) ? "#FF000000"
                        : "black50".equals(ps.subBack) ? "#80000000" : "#00000000");
        mpv.setPropertyString("sub-outline-color", colorHex(ps.subOutlineColor));
        mpv.setPropertyDouble("sub-outline-size", ps.subOutline ? 3 : 0);
        mpv.setPropertyDouble("sub-border-size", ps.subOutline ? 3 : 0);
        mpv.setPropertyString("sub-border-style",
                !ps.subOutline && !"transparent".equals(ps.subBack)
                        ? "opaque-box" : "outline-and-shadow");
        mpv.setPropertyDouble("sub-shadow-offset",
                ps.subShadow ? ps.subShadowStrength * 1.5 : 0);
        mpv.setPropertyString("sub-filter-sdh", ps.stripSdh ? "yes" : "no");
        mpv.setPropertyString("sub-filter-sdh-harder", ps.stripSdh ? "yes" : "no");
        String ass = !ps.libassMpv ? "strip"
                : !ps.libassAss ? "force"
                : "scale".equals(ps.libassMode) ? "scale"
                : "force".equals(ps.libassMode) ? "force" : "no";
        mpv.setPropertyString("sub-ass-override", ass);
        Log.i(TAG, "player sub style size=" + (int) size + " ass=" + ass);
    }

    private static String colorHex(String name) {
        switch (name == null ? "" : name) {
            case "yellow": return "#FFFFFF00";
            case "cyan": return "#FF00FFFF";
            case "green": return "#FF00FF00";
            case "black": return "#FF000000";
            default: return "#FFFFFFFF";
        }
    }

    /** Forced subtitle track (§12.2). mpv thread only. */
    private void selectForcedSubtitleNow() {
        if (!ps.forcedSubs) return;
        try {
            MPV mpv = mpvView.getMpv();
            String count = mpv.getPropertyString("track-list/count");
            int n = count == null ? 0 : Integer.parseInt(count.trim());
            for (int i = 0; i < n; i++) {
                if (!"sub".equals(mpv.getPropertyString("track-list/" + i + "/type"))) continue;
                String forced = mpv.getPropertyString("track-list/" + i + "/forced");
                String ttl = mpv.getPropertyString("track-list/" + i + "/title");
                if ("yes".equals(forced)
                        || (ttl != null && ttl.toLowerCase(Locale.US).contains("forced"))) {
                    String id = mpv.getPropertyString("track-list/" + i + "/id");
                    if (id != null) {
                        mpv.setPropertyString("sid", id);
                        Log.i(TAG, "player forced subtitle sid=" + id);
                    }
                    return;
                }
            }
        } catch (Throwable ignored) {
        }
    }

    private void toggleMute() {
        muted = !muted;
        executeMpv(() -> {
            mpvView.getMpv().setPropertyBoolean("mute", muted);
            if (muted && ps.subOnMute) {
                String sid = mpvView.getMpv().getPropertyString("sid");
                if (sid == null || "no".equals(sid)) {
                    mpvView.getMpv().setPropertyString("sid", "auto");
                }
            }
        });
        Toast.makeText(this, muted ? "كُتم الصوت" : "أُلغي الكتم",
                Toast.LENGTH_SHORT).show();
        showControls();
    }

    private void parseSponsor(String m) {
        if (!m.startsWith("sponsor\t")) return;
        for (String part : m.substring(8).split(",")) {
            String[] ab = part.trim().split("-");
            if (ab.length != 2) continue;
            try {
                double a = Double.parseDouble(ab[0]);
                double b = Double.parseDouble(ab[1]);
                if (b > a) sponsorSegs.add(new double[]{a, b});
            } catch (NumberFormatException ignored) {
            }
        }
        Log.i(TAG, "sponsorblock segments=" + sponsorSegs.size());
    }

    private void parseAltSources(String json) {
        if (json.isEmpty()) return;
        try {
            JSONArray arr = new JSONArray(json);
            for (int i = 0; i < arr.length() && altSources.size() < 40; i++) {
                JSONObject o = arr.getJSONObject(i);
                AltSource s = new AltSource();
                s.label = o.optString("label");
                s.url = o.optString("url");
                s.headers = o.optString("headers");
                s.addon = o.optString("addon");
                s.binge = o.optString("binge");
                if (!s.url.isEmpty()) altSources.add(s);
                if (s.url.equals(url)) {
                    currentAddon = s.addon;
                    if (currentBinge.isEmpty()) currentBinge = s.binge;
                }
            }
        } catch (Throwable t) {
            Log.w(TAG, "alt sources parse failed");
        }
    }

    private static String orEmpty(String s) {
        return s == null ? "" : s;
    }

    private FrameLayout.LayoutParams matchParent() {
        return new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT);
    }


    private int dp(int v) {
        return Math.round(v * getResources().getDisplayMetrics().density);
    }

    private GradientDrawable rounded(int argb, float radiusDp) {
        GradientDrawable g = new GradientDrawable();
        g.setColor(argb);
        g.setCornerRadius(dp((int) radiusDp));
        return g;
    }

    private GradientDrawable circleBg(int argb) {
        GradientDrawable g = new GradientDrawable();
        g.setShape(GradientDrawable.OVAL);
        g.setColor(argb);
        g.setStroke(dp(1), Color.argb(90, 255, 255, 255));
        return g;
    }

    /** Circular translucent icon button, Mawj player shape. */
    private TextView circleButton(String glyph, int sizeDp, float textSp,
                                  View.OnClickListener click) {
        TextView b = new TextView(this);
        b.setText(glyph);
        b.setTextColor(Color.WHITE);
        b.setTextSize(textSp);
        b.setGravity(Gravity.CENTER);
        b.setBackground(circleBg(Color.argb(70, 10, 14, 22)));
        b.setOnClickListener(click);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(dp(sizeDp), dp(sizeDp));
        lp.setMargins(dp(6), dp(6), dp(6), dp(6));
        b.setLayoutParams(lp);
        return b;
    }

    /** Dark capsule button with spacing, Mawj bottom bar shape. */
    private TextView capsuleButton(String text, View.OnClickListener click) {
        TextView b = new TextView(this);
        b.setText(text);
        b.setTextColor(Color.WHITE);
        b.setTextSize(15);
        b.setGravity(Gravity.CENTER);
        b.setPadding(dp(18), dp(10), dp(18), dp(10));
        b.setBackground(rounded(Color.argb(235, 24, 30, 42), 999));
        b.setOnClickListener(click);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT);
        lp.setMargins(dp(5), dp(4), dp(5), dp(4));
        b.setLayoutParams(lp);
        return b;
    }

    private String seasonEpisodeLabel() {
        String[] parts = meta.split("\t", -1);
        if (parts.length >= 3) {
            String[] v = parts[2].split(":");
            if (v.length >= 3) {
                return "الموسم " + v[v.length - 2] + " · الحلقة " + v[v.length - 1];
            }
        }
        return "";
    }

    /** Mawj player chrome: title+back top-right, icons top-left,
     *  translucent circles centre, dark rounded bottom bar. */
    private void buildPlayerChrome() {
        // ---- top bar (RTL: first child is rightmost) ----
        topBar = new LinearLayout(this);
        topBar.setOrientation(LinearLayout.HORIZONTAL);
        topBar.setGravity(Gravity.CENTER_VERTICAL);
        topBar.setLayoutDirection(View.LAYOUT_DIRECTION_RTL);
        topBar.setPadding(dp(18), dp(14), dp(18), dp(10));
        topBar.setBackgroundColor(Color.argb(165, 0, 0, 0));
        topBar.addView(circleButton("→", 52, 22, v -> finish()));
        LinearLayout titles = new LinearLayout(this);
        titles.setOrientation(LinearLayout.VERTICAL);
        titles.setLayoutDirection(View.LAYOUT_DIRECTION_RTL);
        String se = seasonEpisodeLabel();
        if (!se.isEmpty()) {
            TextView seView = new TextView(this);
            seView.setText(se);
            seView.setTextColor(Color.argb(210, 255, 255, 255));
            seView.setTextSize(13);
            seView.setGravity(Gravity.RIGHT);
            titles.addView(seView);
        }
        TextView titleView = new TextView(this);
        titleView.setText(title);
        titleView.setTextColor(Color.WHITE);
        titleView.setTextSize(24);
        titleView.setTypeface(Typeface.DEFAULT_BOLD);
        titleView.setSingleLine(true);
        titleView.setGravity(Gravity.RIGHT);
        titleView.setEllipsize(android.text.TextUtils.TruncateAt.END);
        titles.addView(titleView);
        LinearLayout.LayoutParams titleLp = new LinearLayout.LayoutParams(
                0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        titleLp.setMargins(dp(10), 0, dp(10), 0);
        titles.setLayoutParams(titleLp);
        topBar.addView(titles);
        lockBtn = circleButton("🔒", 52, 19, v -> setControlsLocked(!controlsLocked));
        topBar.addView(lockBtn);
        if (ps.miniPlayer) {
            topBar.addView(circleButton("⧉", 52, 20, v -> enterPip()));
        }
        topBar.addView(circleButton("☰", 52, 20, v -> showSourcesDialog()));
        FrameLayout.LayoutParams tp = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT);
        tp.gravity = Gravity.TOP;
        topBar.setLayoutParams(tp);
        root.addView(topBar);

        // ---- centre transport circles ----
        centerBar = new LinearLayout(this);
        centerBar.setOrientation(LinearLayout.HORIZONTAL);
        centerBar.setGravity(Gravity.CENTER);
        centerBar.setLayoutDirection(View.LAYOUT_DIRECTION_LTR);
        centerBar.addView(circleButton("↺" + ps.skipBack, 76, 20, v -> { seek(-ps.skipBack); showControls(); }));
        playPauseBtn = circleButton("❚❚", 92, 30, v -> togglePause());
        centerBar.addView(playPauseBtn);
        centerBar.addView(circleButton("↻" + ps.skipForward, 76, 20, v -> { seek(ps.skipForward); showControls(); }));
        FrameLayout.LayoutParams cenp = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT,
                FrameLayout.LayoutParams.WRAP_CONTENT);
        cenp.gravity = Gravity.CENTER;
        centerBar.setLayoutParams(cenp);
        root.addView(centerBar);

        // ---- bottom dark rounded bar ----
        bottomBar = new LinearLayout(this);
        bottomBar.setOrientation(LinearLayout.VERTICAL);
        bottomBar.setLayoutDirection(View.LAYOUT_DIRECTION_RTL);
        bottomBar.setPadding(dp(22), dp(12), dp(22), dp(14));
        bottomBar.setBackground(rounded(Color.argb(242, 13, 17, 26), 26));
        LinearLayout seekRow = new LinearLayout(this);
        seekRow.setOrientation(LinearLayout.HORIZONTAL);
        seekRow.setLayoutDirection(View.LAYOUT_DIRECTION_LTR);
        seekRow.setGravity(Gravity.CENTER_VERTICAL);
        timeLabel = new TextView(this);
        timeLabel.setText("‏0:00 / 0:00‏");
        timeLabel.setTextDirection(View.TEXT_DIRECTION_LTR);
        timeLabel.setTextColor(Color.WHITE);
        timeLabel.setTextSize(14);
        seekRow.addView(timeLabel);
        seekBar = new SeekBar(this);
        seekBar.setMax(1000);
        seekBar.setPadding(dp(14), dp(6), dp(14), dp(6));
        seekBar.setMinHeight(dp(6));
        seekBar.setMaxHeight(dp(6));
        GradientDrawable track = rounded(Color.argb(90, 255, 255, 255), 999);
        track.setSize(-1, dp(4));
        GradientDrawable fill = rounded(Color.rgb(232, 197, 119), 999);
        fill.setSize(-1, dp(4));
        LayerDrawable layers = new LayerDrawable(new android.graphics.drawable.Drawable[]{
                track, new ClipDrawable(fill, Gravity.LEFT, ClipDrawable.HORIZONTAL)});
        layers.setId(0, android.R.id.background);
        layers.setId(1, android.R.id.progress);
        seekBar.setProgressDrawable(layers);
        GradientDrawable thumb = new GradientDrawable();
        thumb.setShape(GradientDrawable.OVAL);
        thumb.setColor(Color.WHITE);
        thumb.setSize(dp(14), dp(14));
        seekBar.setThumb(thumb);
        seekBar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar b, int p, boolean u) {
                if (u && ps.seekThumbnails && snapDur > 0 && timeLabel != null) {
                    double target = snapDur * p / 1000.0;
                    timeLabel.setText("\u2066" + fmtTime(target) + " / "
                            + fmtTime(snapDur) + "\u2069");
                }
            }
            @Override public void onStartTrackingTouch(SeekBar b) {
                userSeeking = true;
                showControls();
            }
            @Override public void onStopTrackingTouch(SeekBar b) {
                userSeeking = false;
                double dur = snapDur;
                if (dur > 0) {
                    double target = dur * b.getProgress() / 1000.0;
                    executeMpv(() -> mpvView.getMpv().command(
                            new String[]{"seek", String.valueOf(target), "absolute"}));
                }
                showControls();
            }
        });
        LinearLayout.LayoutParams seekLp = new LinearLayout.LayoutParams(
                0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        seekRow.addView(seekBar, seekLp);
        bottomBar.addView(seekRow);

        LinearLayout controls = new LinearLayout(this);
        controls.setOrientation(LinearLayout.HORIZONTAL);
        controls.setLayoutDirection(View.LAYOUT_DIRECTION_RTL);
        controls.setGravity(Gravity.CENTER_VERTICAL);
        controls.addView(capsuleButton("الترجمات  CC", v -> showTrackDialog("sub")));
        controls.addView(capsuleButton("الصوت", v -> showTrackDialog("audio")));
        speedBtn = capsuleButton("السرعة  ×1", v -> cycleSpeed());
        controls.addView(speedBtn);
        aspectBtn = capsuleButton("الأبعاد  ملاءمة", v -> cycleAspect());
        controls.addView(aspectBtn);
        controls.addView(capsuleButton("المزيد  ✦", v -> showMoreDialog()));
        View spacer = new View(this);
        controls.addView(spacer, new LinearLayout.LayoutParams(0, 1, 1f));
        endsLabel = new TextView(this);
        endsLabel.setTextColor(Color.argb(220, 255, 255, 255));
        endsLabel.setTextSize(14);
        endsLabel.setVisibility(View.GONE);
        controls.addView(endsLabel);
        // Next-episode data does not reach the player yet (stage د);
        // the button stays hidden rather than dead.
        TextView nextBtn = capsuleButton("الحلقة التالية  ⏭", v -> {});
        nextBtn.setVisibility(View.GONE);
        controls.addView(nextBtn);
        bottomBar.addView(controls);
        FrameLayout.LayoutParams cp = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT);
        cp.gravity = Gravity.BOTTOM;
        cp.setMargins(dp(18), dp(12), dp(18), dp(16));
        bottomBar.setLayoutParams(cp);
        root.addView(bottomBar);
        if (ps.oldShape) {
            // الشكل القديم: no centre circles, plain bars.
            centerBar.setVisibility(View.GONE);
            topBar.setBackgroundColor(Color.TRANSPARENT);
            bottomBar.setBackgroundColor(Color.argb(200, 0, 0, 0));
        }
    }

    private void setControlsLocked(boolean locked) {
        controlsLocked = locked;
        if (lockBtn != null) lockBtn.setText(locked ? "🔓" : "🔒");
        if (locked) {
            uiHandler.removeCallbacks(hideControls);
            if (bottomBar != null) bottomBar.setVisibility(View.GONE);
            if (centerBar != null) centerBar.setVisibility(View.GONE);
            if (topBar != null) topBar.setVisibility(View.VISIBLE);
            Toast.makeText(this, "قُفلت عناصر التحكم", Toast.LENGTH_SHORT).show();
        } else {
            showControls();
        }
    }

    private void enterPip() {
        try {
            PictureInPictureParams params = new PictureInPictureParams.Builder()
                    .setAspectRatio(new Rational(16, 9)).build();
            enterPictureInPictureMode(params);
        } catch (Throwable t) {
            Toast.makeText(this, "صورة داخل صورة غير متاحة هنا",
                    Toast.LENGTH_SHORT).show();
        }
    }

    /** Mawj resize cycle (§6): Fit / Fill / Zoom. */
    private void cycleAspect() {
        aspectMode = (aspectMode + 1) % 3;
        String[] labels = {"ملاءمة", "ملء", "تكبير"};
        executeMpv(() -> {
            if (aspectMode == 0) {
                mpvView.getMpv().setPropertyString("keepaspect", "yes");
                mpvView.getMpv().setPropertyDouble("panscan", 0);
            } else if (aspectMode == 1) {
                mpvView.getMpv().setPropertyString("keepaspect", "no");
                mpvView.getMpv().setPropertyDouble("panscan", 0);
            } else {
                mpvView.getMpv().setPropertyString("keepaspect", "yes");
                mpvView.getMpv().setPropertyDouble("panscan", 1);
            }
        });
        if (aspectBtn != null) aspectBtn.setText("الأبعاد  " + labels[aspectMode]);
        showControls();
    }

    private void showMoreDialog() {
        showControls();
        String[] items = {"المصادر", "حجم الترجمة", "توقيت الترجمة", "مؤقّت النوم", muted ? "إلغاء الكتم" : "كتم الصوت"};
        new AlertDialog.Builder(this)
                .setTitle("المزيد")
                .setItems(items, (d, which) -> {
                    if (which == 0) showSourcesDialog();
                    else if (which == 1) cycleSubSize();
                    else if (which == 2) cycleSubDelay();
                    else if (which == 3) cycleSleep();
                    else toggleMute();
                })
                .show();
    }


    private boolean startMpv() {
        try {
            File config = new File(getFilesDir(), "mpv");
            File cache = new File(getCacheDir(), "mpv");
            File fonts = new File(getFilesDir(), "subfonts");
            //noinspection ResultOfMethodCallIgnored
            config.mkdirs();
            //noinspection ResultOfMethodCallIgnored
            cache.mkdirs();
            //noinspection ResultOfMethodCallIgnored
            fonts.mkdirs();
            mpvView = new FalconMpvView(this, null, legacyVo, fonts.getAbsolutePath(), ps, cache.getAbsolutePath());
            // BaseMPVView.surfaceCreated resets vo to voInUse ("gpu" by
            // default); pin it to the owner's path before the surface.
            mpvView.setVo("gpu-next".equals(ps.renderer) ? "gpu-next" : legacyVo ? "gpu" : "mediacodec_embed");
            root.addView(mpvView, 0, matchParent());
            File ca = new File(config, "cacert.pem");
            try (InputStream in = getAssets().open("cacert.pem");
                 FileOutputStream out = new FileOutputStream(ca)) {
                byte[] buf = new byte[8192];
                int n;
                while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
            } catch (Throwable ignored) {
            }
            mpvView.initialize(config.getAbsolutePath(), cache.getAbsolutePath());
            MPV mpv = mpvView.getMpv();
            logObserver = (prefix, level, text) ->
                    Log.i(TAG, "mpv[" + prefix + "] " + sanitize(text.trim()));
            mpv.addLogObserver(logObserver);
            observer = new MPV.EventObserver() {
                @Override public void eventProperty(String p) {}
                @Override public void eventProperty(String p, long v) {
                    onProperty(p, v);
                }
                @Override public void eventProperty(String p, boolean v) {
                    onProperty(p, v);
                }
                @Override public void eventProperty(String p, String v) {
                    onProperty(p, v);
                }
                @Override public void eventProperty(String p, double v) {
                    onProperty(p, v);
                }
                @Override public void eventProperty(String p, MPVNode v) {}
                @Override public void event(int eventId, MPVNode data) {
                    onEvent(eventId, data);
                }
            };
            mpv.addObserver(observer);
            // Load only once the surface exists (vo needs it); our
            // callback is registered after the view's own, so vo and
            // force-window are already applied when we load.
            mpvView.getHolder().addCallback(new SurfaceHolder.Callback() {
                @Override public void surfaceCreated(SurfaceHolder h) {
                    surfaceReady = true;
                    Log.i(TAG, "player surface ready");
                    executeMpv(() -> {
                        if (ca.exists()) {
                            mpvView.getMpv().setOptionString(
                                    "tls-ca-file", ca.getAbsolutePath());
                        }
                        applySubStyleNow();
                        SharedPreferences prefs =
                                getSharedPreferences("player", MODE_PRIVATE);
                        float size = prefs.getFloat("sub_size", 0);
                        if (size > 0) {
                            mpvView.getMpv().setPropertyDouble("sub-font-size", size);
                        }
                        float delay = prefs.getFloat("sub_delay", 0);
                        if (delay != 0) {
                            mpvView.getMpv().setPropertyDouble("sub-delay", delay);
                        }
                        loadCurrentSourceNow(false);
                    });
                }
                @Override public void surfaceChanged(SurfaceHolder h, int f, int w, int ht) {}
                @Override public void surfaceDestroyed(SurfaceHolder h) {
                    surfaceReady = false;
                }
            });
            attachTap(mpvView); // one tap target only: root+view double-fired and toggled controls twice
            Log.i(TAG, legacyVo
                    ? "libmpv started vo=gpu hwdec=mediacodec-copy (legacy_vo)"
                    : "libmpv started vo=mediacodec_embed hwdec=mediacodec");
            Log.i(TAG, "mpv single-thread executor ready");
            return true;
        } catch (Throwable t) {
            Log.e(TAG, "libmpv init failed", t);
            if (mpvView != null) {
                root.removeView(mpvView);
                mpvView = null;
            }
            return false;
        }
    }

    /**
     * Mawj loadCurrentSourceNow (§2.3). Runs on the mpv thread only.
     * Same url+headers+subtitles again: no second loadfile.
     */
    private void loadCurrentSourceNow(boolean force) {
        if (released.get() || mpvView == null) return;
        String key = url + "\n" + headers + "\n" + subtitles;
        MPV mpv = mpvView.getMpv();
        if (!force && key.equals(loadedKey)) {
            applyRequestHeadersNow(headers);
            mpv.setPropertyBoolean("pause", userPaused);
            Log.i(TAG, "player same source, loadfile skipped");
            return;
        }
        int gen = generation.incrementAndGet();
        switchPending = true;
        currentEntryId = -1;
        sawProgress = false;
        snapEof = false;
        errorShown = false;
        loadIssuedAt = System.currentTimeMillis();
        runOnUiThread(() -> {
            errorBar.setVisibility(View.GONE);
            showLoading("يُفتح البث…");
        });
        applyRequestHeadersNow(headers); // ALWAYS before loadfile
        mpv.setPropertyBoolean("pause", userPaused);
        mpv.setPropertyString("aid", "auto");
        int rc = mpv.command(new String[]{"loadfile", url, "replace"});
        loadedKey = key;
        Log.i(TAG, "player loadfile issued gen=" + gen + " rc=" + rc
                + " resume=" + pendingResume + " headers-before-loadfile");
        if (rc != 0) {
            onPlaybackError(rc, gen);
            return;
        }
        String[] subs = subtitles.isEmpty() ? new String[0] : subtitles.split("\n");
        int added = 0;
        for (int i = 0; i < subs.length; i++) {
            String sub = subs[i].trim();
            if (sub.isEmpty()) continue;
            // Mawj: first subtitle auto, the rest cached (§2.3).
            mpv.command(new String[]{"sub-add", sub, i == 0 ? "auto" : "cached"});
            added++;
        }
        if (added > 0) Log.i(TAG, "addon subtitles added=" + added);
        mpv.setPropertyBoolean("pause", userPaused);
    }

    /** Mawj applyRequestHeadersNow (§3.3). mpv thread only. */
    private void applyRequestHeadersNow(String raw) {
        MPV mpv = mpvView.getMpv();
        String ua = null;
        List<String> fields = new ArrayList<>();
        for (String line : raw.split("\n")) {
            String h = line.trim();
            if (h.isEmpty()) continue;
            int colon = h.indexOf(':');
            if (colon <= 0) continue;
            String k = h.substring(0, colon).trim();
            String v = h.substring(colon + 1).trim();
            if (k.isEmpty() || v.isEmpty()) continue;
            if (k.equalsIgnoreCase("Range")) continue; // dropped (§3.2)
            if (k.equalsIgnoreCase("User-Agent")) {
                ua = v;
                continue;
            }
            fields.add(k + ": " + v.replace(",", "\\,"));
        }
        // UA alone in user-agent; reset to default when absent so the
        // previous source's UA never leaks into this one.
        mpv.setOptionString("user-agent", ua == null ? DEFAULT_UA : ua);
        // Set even when empty: clears the previous source's headers.
        mpv.setPropertyString("http-header-fields", String.join(",", fields));
        Log.i(TAG, "addon stream headers applied=" + fields.size()
                + " ua=" + (ua != null));
    }

    // ---- observed properties + events (mpv event thread) ----

    private void onProperty(String p, boolean v) {
        if (switchPending || released.get()) return;
        switch (p) {
            case "pause": snapPaused = v; break;
            case "paused-for-cache":
                snapCache = v;
                postUi(this::updateSeekUi);
                break;
            case "eof-reached":
                snapEof = v;
                if (v && sawProgress && !userStopped) {
                    Log.i(TAG, "player eof reached");
                    postUi(this::onEnded);
                }
                break;
            default: break;
        }
    }

    private void onProperty(String p, double v) {
        if (switchPending || released.get()) return;
        switch (p) {
            case "time-pos":
                snapPos = v;
                if (v > 0 && !sawProgress) {
                    sawProgress = true;
                    Log.i(TAG, "libmpv playing time-pos=" + v);
                    saveLastLink();
                    postUi(() -> status.setVisibility(View.GONE));
                }
                if (v > 0) {
                    saveProgressThrottled(v);
                    skipSponsor(v);
                    checkSleep();
                }
                long now = System.currentTimeMillis();
                if (now - lastUiUpdate > 250) {
                    lastUiUpdate = now;
                    postUi(this::updateSeekUi);
                }
                break;
            case "duration": snapDur = v; break;
            case "cache-buffering-state":
                snapCachePct = v;
                if (snapCache) postUi(this::updateSeekUi);
                break;
            case "cache-speed": snapCacheSpeed = v; break;
            default: break;
        }
    }

    private void onProperty(String p, long v) {
        onProperty(p, (double) v);
    }

    private void onProperty(String p, String v) {
        if (released.get()) return;
        if ("hwdec-current".equals(p)) {
            Log.i(TAG, "player hwdec-current=" + v);
        }
    }

    private void onEvent(int eventId, MPVNode data) {
        if (released.get()) return;
        if (eventId == MPV.mpvEvent.MPV_EVENT_START_FILE) {
            long entry = nodeLong(data, "playlist_entry_id");
            currentEntryId = entry;
            switchPending = false;
            Log.i(TAG, "player start-file gen=" + generation.get() + " entry=" + entry);
            postUi(() -> {
                if (!sawProgress) showLoading("يُقرأ المصدر…");
            });
        } else if (eventId == MPV.mpvEvent.MPV_EVENT_FILE_LOADED
                || eventId == MPV.mpvEvent.MPV_EVENT_PLAYBACK_RESTART) {
            if (switchPending) return;
            Log.i(TAG, "player file-loaded gen=" + generation.get());
            postUi(() -> {
                if (!sawProgress) showLoading("يُجهَّز التشغيل…");
            });
            executeMpv(this::selectForcedSubtitleNow);
            // Resume seek once, after load (Mawj §7).
            if (pendingResume > 1 && !initialSeekApplied) {
                initialSeekApplied = true;
                double target = pendingResume;
                pendingResume = -1;
                executeMpv(() -> mpvView.getMpv().command(new String[]{
                        "seek", String.valueOf(target), "absolute"}));
                Log.i(TAG, "player resume seek=" + target);
            }
        } else if (eventId == MPV.mpvEvent.MPV_EVENT_END_FILE) {
            long entry = nodeLong(data, "playlist_entry_id");
            if (entry != -1 && currentEntryId != -1 && entry != currentEntryId) {
                Log.i(TAG, "player stale end-file dropped entry=" + entry);
                return; // previous source: generation guard (§2.4)
            }
            long reason = nodeLong(data, "reason");
            long error = nodeLong(data, "error");
            Log.i(TAG, "player end-file reason=" + reason + " error=" + error
                    + " gen=" + generation.get());
            // reason 4 = error; keep-open keeps the file for retry.
            if (reason == 4 && !userStopped && !userPaused) {
                onPlaybackError((int) error, generation.get());
            }
        }
    }

    private static long nodeLong(MPVNode data, String key) {
        try {
            if (data == null) return -1;
            MPVNode n = data.get(key);
            if (n == null) return -1;
            Long v = n.asInt();
            return v == null ? -1 : v;
        } catch (Throwable t) {
            return -1;
        }
    }

    private void onEnded() {
        String[] parts = meta.split("\t", -1);
        boolean movie = parts.length < 2 || "movie".equals(parts[1]);
        if (movie && ps.movieRecommendations) {
            new AlertDialog.Builder(this)
                    .setTitle("انتهى الفيلم")
                    .setMessage("اقتراحات مشابهة تظهر في صفحة العمل داخل Falcon.")
                    .setPositiveButton("إغلاق", (d, w) -> finish())
                    .setNegativeButton("إعادة التشغيل", (d, w) -> {
                        pendingResume = -1;
                        initialSeekApplied = true;
                        executeMpv(() -> {
                            mpvView.getMpv().command(new String[]{
                                    "seek", "0", "absolute"});
                            mpvView.getMpv().setPropertyBoolean("pause", false);
                        });
                        userPaused = false;
                    })
                    .show();
        } else {
            finish();
        }
    }

    private void postUi(Runnable r) {
        uiHandler.post(() -> {
            if (!released.get() && !isFinishing()) r.run();
        });
    }

    // ---- errors, refresh, last link (Mawj §9, §3.5) ----

    private void onPlaybackError(int code, int gen) {
        if (gen != generation.get() || released.get() || errorShown) return;
        errorShown = true;
        // mpv error codes (§9): -13 loading failed is the common one.
        String cause = code == -13 ? "فشل تحميل المصدر"
                : code == -10 ? "لا شيء يُشغَّل" : "";
        Log.w(TAG, "mpv playback error code=" + code + " cause=" + cause
                + " headers=" + (headers.isEmpty() ? 0 : headers.split("\n").length)
                + " tls=" + url.startsWith("https"));
        deleteLastLink();
        // Expiring-credential link: refresh once from the same addon /
        // bingeGroup at the saved position (§9.1).
        if (!credentialRefreshTried && looksCredentialed(url)) {
            AltSource fresh = findRefreshCandidate();
            if (fresh != null) {
                credentialRefreshTried = true;
                Log.i(TAG, "player credential refresh once addon=" + fresh.addon);
                switchToSource(fresh, snapPos);
                return;
            }
        }
        if (code == -13) diagnoseMinus13(gen);
        showError("تعذّر فتح هذا المصدر."
                + (code != 0 ? "\nرمز الخطأ " + code
                + (cause == null || cause.isEmpty() ? "" : " — " + cause) : ""),
                code);
    }

    private boolean looksCredentialed(String u) {
        String l = u.toLowerCase(Locale.US);
        return l.contains("token") || l.contains("auth") || l.contains("expires")
                || l.contains("signature") || l.contains("sig=") || l.contains("key=")
                || l.contains("debrid") || l.contains("real-debrid")
                || l.contains("alldebrid") || l.contains("torbox")
                || l.contains("premiumize");
    }

    private AltSource findRefreshCandidate() {
        AltSource fallback = null;
        for (AltSource s : altSources) {
            if (s.url.equals(url)) continue;
            boolean sameAddon = !currentAddon.isEmpty() && currentAddon.equals(s.addon);
            boolean sameBinge = !currentBinge.isEmpty() && currentBinge.equals(s.binge);
            if (sameAddon && sameBinge) return s;
            if (sameAddon && fallback == null) fallback = s;
        }
        return fallback;
    }

    /** -13 = loading failed: probe headers/TLS/link validity, log only. */
    private void diagnoseMinus13(int gen) {
        final String probeUrl = url;
        final String probeHeaders = headers;
        new Thread(() -> {
            String verdict;
            try {
                HttpURLConnection c =
                        (HttpURLConnection) new URL(probeUrl).openConnection();
                c.setConnectTimeout(8000);
                c.setReadTimeout(8000);
                c.setInstanceFollowRedirects(true);
                for (String line : probeHeaders.split("\n")) {
                    int colon = line.indexOf(':');
                    if (colon > 0) {
                        c.setRequestProperty(line.substring(0, colon).trim(),
                                line.substring(colon + 1).trim());
                    }
                }
                c.setRequestProperty("Range", "bytes=0-1023");
                int statusCode = c.getResponseCode();
                verdict = "http=" + statusCode;
                c.disconnect();
            } catch (Throwable t) {
                verdict = "probe-failed=" + t.getClass().getSimpleName();
            }
            Log.w(TAG, "mpv error -13 diagnosis " + verdict
                    + " gen=" + gen + " host-only-logged");
        }, "falcon-probe").start();
    }

    private void showError(String message, int code) {
        postUi(() -> {
            status.setVisibility(View.VISIBLE);
            status.setText(message);
            errorBar.setVisibility(View.VISIBLE);
            showControls();
            Log.i(TAG, "player error shown code=" + code + " retry+sources ready");
        });
    }

    private void retry() {
        errorShown = false;
        pendingResume = snapPos > 1 ? snapPos : -1;
        initialSeekApplied = pendingResume <= 1;
        Log.i(TAG, "player retry at pos=" + snapPos);
        executeMpv(() -> loadCurrentSourceNow(true));
        showControls();
    }

    private void saveLastLink() {
        if (ps.privateViewing || !ps.reuseLastLink) return;
        try {
            getSharedPreferences("player_link", MODE_PRIVATE).edit()
                    .putString("url", url)
                    .putString("headers", headers)
                    .putString("meta", meta)
                    .putString("binge", currentBinge)
                    .putString("title", title)
                    .putLong("ts", System.currentTimeMillis())
                    .apply();
        } catch (Throwable ignored) {
        }
    }

    private void deleteLastLink() {
        try {
            getSharedPreferences("player_link", MODE_PRIVATE).edit().clear().apply();
            Log.i(TAG, "player last-link cache deleted after failure");
        } catch (Throwable ignored) {
        }
    }

    // ---- source switching inside the player (Mawj §9.6) ----

    private void showSourcesDialog() {
        showControls();
        if (altSources.isEmpty()) {
            Toast.makeText(this, "لا مصادر بديلة هنا — يُرجع لصفحة المصادر",
                    Toast.LENGTH_SHORT).show();
            finish();
            return;
        }
        String[] labels = new String[altSources.size()];
        for (int i = 0; i < altSources.size(); i++) {
            AltSource s = altSources.get(i);
            labels[i] = (s.url.equals(url) ? "✓ " : "")
                    + (s.label.isEmpty() ? s.addon : s.label);
        }
        new AlertDialog.Builder(this)
                .setTitle("المصادر")
                .setItems(labels, (d, which) -> {
                    AltSource s = altSources.get(which);
                    if (!s.url.equals(url)) switchToSource(s, snapPos);
                })
                .show();
    }

    private void switchToSource(AltSource s, double resumePos) {
        // Reset per-source state (Mawj §2.4): error, snapshot, tracks.
        url = s.url;
        headers = s.headers;
        currentAddon = s.addon;
        if (!s.binge.isEmpty()) currentBinge = s.binge;
        snapPos = resumePos;
        snapDur = 0;
        snapCache = false;
        errorShown = false;
        pendingResume = resumePos > 1 ? resumePos : -1;
        initialSeekApplied = pendingResume <= 1;
        Log.i(TAG, "player switch source addon=" + s.addon + " resume=" + resumePos);
        postUi(() -> {
            errorBar.setVisibility(View.GONE);
            showLoading("يُفتح البث…");
            showControls();
        });
        executeMpv(() -> loadCurrentSourceNow(true));
    }

    // ---- controls (shape unchanged from #333) ----

    private void skipSponsor(double pos) {
        if (!ps.skipIntro || sponsorSegs.isEmpty() || userPaused) return;
        long now = System.currentTimeMillis();
        if (now - lastSkipAt < 1500) return;
        for (double[] seg : sponsorSegs) {
            if (pos >= seg[0] && pos < seg[1] - 0.5) {
                if ("none".equals(ps.autoSkip)) {
                    String key = seg[0] + "-" + seg[1];
                    if (!key.equals(sponsorToastKey)) {
                        sponsorToastKey = key;
                        postUi(() -> Toast.makeText(this,
                                "مقطع رعاية — التخطي التلقائي موقوف",
                                Toast.LENGTH_SHORT).show());
                    }
                    return;
                }
                lastSkipAt = now;
                double target = seg[1];
                executeMpv(() -> mpvView.getMpv().command(new String[]{
                        "seek", String.valueOf(target), "absolute"}));
                Log.i(TAG, "sponsorblock skipped " + seg[0] + "-" + seg[1]);
                postUi(() -> Toast.makeText(this,
                        "تُخطّي مقطع رعاية تلقائيًا", Toast.LENGTH_SHORT).show());
                return;
            }
        }
    }

    private void checkSleep() {
        if (sleepDeadline > 0 && System.currentTimeMillis() > sleepDeadline) {
            sleepDeadline = 0;
            userPaused = true;
            executeMpv(() -> mpvView.getMpv().setPropertyBoolean("pause", true));
            postUi(() -> {
                showControls();
                Toast.makeText(this, "أُوقف بمؤقّت النوم", Toast.LENGTH_LONG).show();
            });
        }
    }

    /** No frames in 30s: honest slow-source state with retry/sources. */
    private void startStallWatchdog() {
        new Thread(() -> {
            while (!released.get() && !isFinishing() && !userStopped) {
                try {
                    Thread.sleep(5000);
                } catch (InterruptedException e) {
                    return;
                }
                if (!sawProgress && !userPaused && !errorShown
                        && loadIssuedAt > 0
                        && System.currentTimeMillis() - loadIssuedAt > 30000) {
                    Log.w(TAG, "libmpv produced no frames in 30s gen="
                            + generation.get());
                    errorShown = true;
                    showError("المصدر بطيء أو متعذّر.", 0);
                }
            }
        }, "falcon-stall").start();
    }

    /**
     * Fence guard (Mawj §11.1): count sync_file fds every 10s; growth
     * of 200+ in one interval reopens at the same position with
     * hwdec=no for the rest of the session.
     */
    private void startFdMonitor() {
        new Thread(() -> {
            int lastSync = -1;
            while (!released.get() && !isFinishing() && !userStopped) {
                try {
                    File[] fds = new File("/proc/self/fd").listFiles();
                    int total = fds == null ? -1 : fds.length;
                    int sync = 0;
                    int dmabuf = 0;
                    if (fds != null) {
                        for (File fd : fds) {
                            try {
                                String target = android.system.Os.readlink(
                                        fd.getAbsolutePath());
                                if (target.contains("sync_file")) sync++;
                                if (target.contains("dmabuf")) dmabuf++;
                            } catch (Throwable ignored) {
                            }
                        }
                    }
                    long rssKb = -1;
                    try {
                        for (String line : java.nio.file.Files.readAllLines(
                                java.nio.file.Paths.get("/proc/self/status"))) {
                            if (line.startsWith("VmRSS:")) {
                                rssKb = Long.parseLong(line.replaceAll("[^0-9]", ""));
                                break;
                            }
                        }
                    } catch (Throwable ignored) {
                    }
                    Log.i(TAG, "falcon-fd count=" + total
                            + " sync_file=" + sync
                            + " dmabuf=" + dmabuf
                            + " rss_kb=" + rssKb);
                    if (lastSync >= 0 && sync - lastSync >= 200 && !softwareForced) {
                        softwareForced = true;
                        double pos = snapPos;
                        Log.w(TAG, "fence guard: sync_file grew " + (sync - lastSync)
                                + " in 10s, reopening hwdec=no at pos=" + pos);
                        pendingResume = pos > 1 ? pos : -1;
                        initialSeekApplied = pendingResume <= 1;
                        executeMpv(() -> {
                            mpvView.getMpv().setOptionString("hwdec", "no");
                            loadCurrentSourceNow(true);
                        });
                        postUi(() -> Toast.makeText(this,
                                "بُدّل فك الترميز للبرمجي حمايةً من تراكم الملفات",
                                Toast.LENGTH_LONG).show());
                    }
                    lastSync = sync;
                } catch (Throwable ignored) {
                }
                try {
                    Thread.sleep(10000);
                } catch (InterruptedException e) {
                    return;
                }
            }
        }, "falcon-fd-monitor").start();
        Log.i(TAG, "fence guard armed sync_file/10s threshold=200");
    }

    private float touchDownX, touchDownY;
    private long touchDownAt;
    private boolean swipeHandled;

    private void attachTap(View v) {
        v.setOnClickListener(view -> {
            if (!ps.touchGestures || swipeHandled) {
                swipeHandled = false;
                if (!ps.touchGestures) showControls();
                return;
            }
            long now = System.currentTimeMillis();
            if (now - lastTapAt < 350) {
                float w = view.getWidth();
                boolean fwd = lastTapX > w / 2;
                seek(fwd ? ps.skipForward : -ps.skipBack);
                Toast.makeText(this,
                        fwd ? "تقديم " + ps.skipForward : "رجوع " + ps.skipBack,
                        Toast.LENGTH_SHORT).show();
                lastTapAt = 0;
            } else {
                lastTapAt = now;
                setControlsVisible(!controlsShown);
                if (controlsShown) showControls();
            }
        });
        v.setOnTouchListener((view, ev) -> {
            switch (ev.getAction()) {
                case android.view.MotionEvent.ACTION_DOWN:
                    lastTapX = ev.getX();
                    touchDownX = ev.getX();
                    touchDownY = ev.getY();
                    touchDownAt = System.currentTimeMillis();
                    swipeHandled = false;
                    if (ps.touchGestures && ps.holdSpeed) {
                        uiHandler.postDelayed(holdSpeedStart, 550);
                    }
                    break;
                case android.view.MotionEvent.ACTION_MOVE:
                    if (Math.abs(ev.getX() - touchDownX) > dp(24)
                            || Math.abs(ev.getY() - touchDownY) > dp(24)) {
                        uiHandler.removeCallbacks(holdSpeedStart);
                    }
                    break;
                case android.view.MotionEvent.ACTION_UP:
                case android.view.MotionEvent.ACTION_CANCEL:
                    uiHandler.removeCallbacks(holdSpeedStart);
                    if (speedBeforeHold > 0) {
                        double restore = speedBeforeHold;
                        speedBeforeHold = -1;
                        executeMpv(() -> mpvView.getMpv()
                                .setPropertyDouble("speed", restore));
                        swipeHandled = true;
                    } else if (ps.touchGestures) {
                        float dx = ev.getX() - touchDownX;
                        float dy = ev.getY() - touchDownY;
                        long dt = System.currentTimeMillis() - touchDownAt;
                        if (dt < 600 && Math.abs(dx) > dp(90)
                                && Math.abs(dx) > Math.abs(dy) * 1.5f) {
                            if (ps.swipeSeek) {
                                int secs = (int) (dx / dp(12));
                                seek(secs);
                                Toast.makeText(this,
                                        (secs >= 0 ? "تقديم " : "رجوع ")
                                                + Math.abs(secs),
                                        Toast.LENGTH_SHORT).show();
                            }
                            swipeHandled = true;
                        } else if (dt < 600 && Math.abs(dy) > dp(90)
                                && Math.abs(dy) > Math.abs(dx) * 1.5f) {
                            // Right side volume, left side brightness.
                            if (touchDownX > view.getWidth() / 2f) {
                                adjustVolume(dy < 0 ? 1 : -1);
                            } else {
                                adjustBrightness(dy < 0 ? 0.1f : -0.1f);
                            }
                            swipeHandled = true;
                        }
                    }
                    break;
                default:
                    break;
            }
            return false;
        });
    }

    private final Runnable holdSpeedStart = () -> {
        executeMpv(() -> {
            Double cur = mpvView.getMpv().getPropertyDouble("speed");
            speedBeforeHold = cur == null ? 1.0 : cur;
            mpvView.getMpv().setPropertyDouble("speed", ps.holdSpeedValue);
            postUi(() -> Toast.makeText(this,
                    "السرعة ×" + ps.holdSpeedValue, Toast.LENGTH_SHORT).show());
        });
    };

    private void adjustVolume(int dir) {
        try {
            if (audioManager == null) {
                audioManager = (AudioManager) getSystemService(AUDIO_SERVICE);
            }
            audioManager.adjustStreamVolume(AudioManager.STREAM_MUSIC,
                    dir > 0 ? AudioManager.ADJUST_RAISE : AudioManager.ADJUST_LOWER,
                    AudioManager.FLAG_SHOW_UI);
        } catch (Throwable ignored) {
        }
    }

    private void adjustBrightness(float delta) {
        try {
            WindowManager.LayoutParams lp = getWindow().getAttributes();
            float cur = lp.screenBrightness < 0 ? 0.5f : lp.screenBrightness;
            lp.screenBrightness = Math.max(0.05f, Math.min(1f, cur + delta));
            getWindow().setAttributes(lp);
            Toast.makeText(this, "السطوع " + (int) (lp.screenBrightness * 100) + "%",
                    Toast.LENGTH_SHORT).show();
        } catch (Throwable ignored) {
        }
    }

    private void setControlsVisible(boolean show) {
        if (controlsLocked) {
            controlsShown = true;
            if (topBar != null) topBar.setVisibility(View.VISIBLE);
            if (bottomBar != null) bottomBar.setVisibility(View.GONE);
            if (centerBar != null) centerBar.setVisibility(View.GONE);
            return;
        }
        controlsShown = show;
        int vis = show ? View.VISIBLE : View.GONE;
        if (bottomBar != null) bottomBar.setVisibility(vis);
        if (topBar != null) topBar.setVisibility(vis);
        if (centerBar != null) {
            centerBar.setVisibility(ps.oldShape ? View.GONE : vis);
        }
    }

    private void showControls() {
        setControlsVisible(true);
        uiHandler.removeCallbacks(hideControls);
        uiHandler.postDelayed(hideControls, 4000);
    }

    private static String fmtTime(double secs) {
        long t = Math.max(0, (long) secs);
        long h = t / 3600, m = (t % 3600) / 60, sec = t % 60;
        return h > 0 ? String.format(Locale.US, "%d:%02d:%02d", h, m, sec)
                : String.format(Locale.US, "%d:%02d", m, sec);
    }

    private static String fmtSpeed(double bytesPerSec) {
        if (bytesPerSec <= 0) return "";
        if (bytesPerSec >= 1024 * 1024) {
            return String.format(Locale.US, "%.1f MB/s", bytesPerSec / 1048576.0);
        }
        return String.format(Locale.US, "%.0f KB/s", bytesPerSec / 1024.0);
    }

    private void updateSeekUi() {
        if (seekBar == null) return;
        double pos = snapPos;
        double dur = snapDur;
        if (!userSeeking && dur > 0) {
            seekBar.setProgress((int) (1000 * pos / dur));
        }
        String label = "\u2066" + fmtTime(pos) + " / " + fmtTime(dur) + "\u2069";
        if (snapCache) {
            label += "  ·  يُحمَّل…";
            if (snapCachePct >= 0) label += " " + (int) snapCachePct + "%";
            String speed = fmtSpeed(snapCacheSpeed);
            if (!speed.isEmpty()) label += "  ·  " + speed;
        }
        timeLabel.setText(label);
        if (playPauseBtn != null) playPauseBtn.setText(snapPaused ? "▶" : "❚❚");
        if (endsLabel != null && dur > 0 && pos < dur) {
            long endMs = System.currentTimeMillis() + (long) ((dur - pos) * 1000);
            String hhmm = new java.text.SimpleDateFormat("HH:mm", Locale.US)
                    .format(new java.util.Date(endMs));
            endsLabel.setText("ينتهي  \u2066" + hhmm + "\u2069");
            endsLabel.setVisibility(View.VISIBLE);
        }
    }

    private void cycleSleep() {
        sleepMins = sleepMins == 0 ? 15 : sleepMins == 15 ? 30 : sleepMins == 30 ? 60 : 0;
        sleepDeadline = sleepMins == 0 ? 0
                : System.currentTimeMillis() + sleepMins * 60000L;
        Toast.makeText(this, sleepMins == 0 ? "أُلغي مؤقّت النوم"
                : "مؤقّت النوم " + sleepMins + " دقيقة", Toast.LENGTH_SHORT).show();
        showControls();
    }

    /** Track picker with real names; ids, not list positions (§11.3.12). */
    private void showTrackDialog(String type) {
        showControls();
        executeMpv(() -> {
            MPV mpv = mpvView.getMpv();
            List<String> labels = new ArrayList<>();
            List<String> ids = new ArrayList<>();
            if ("sub".equals(type)) {
                labels.add("دون ترجمة");
                ids.add("no");
            }
            try {
                String count = mpv.getPropertyString("track-list/count");
                int n = count == null ? 0 : Integer.parseInt(count.trim());
                for (int i = 0; i < n; i++) {
                    String t = mpv.getPropertyString("track-list/" + i + "/type");
                    if (!type.equals(t)) continue;
                    String id = mpv.getPropertyString("track-list/" + i + "/id");
                    String lang = mpv.getPropertyString("track-list/" + i + "/lang");
                    String ttl = mpv.getPropertyString("track-list/" + i + "/title");
                    String sel = mpv.getPropertyString("track-list/" + i + "/selected");
                    if (ps.preferredOnly && lang != null && !lang.isEmpty()) {
                        String want = "sub".equals(type)
                                ? ps.slang() : ps.alang();
                        String l = lang.toLowerCase(Locale.US);
                        boolean ok = false;
                        for (String code : want.split(",")) {
                            if (l.startsWith(code.trim())) { ok = true; break; }
                        }
                        if (!ok) continue;
                    }
                    StringBuilder label = new StringBuilder();
                    if ("yes".equals(sel)) label.append("✓ ");
                    label.append(lang == null || lang.isEmpty() ? "مسار " + id : lang);
                    if (ttl != null && !ttl.isEmpty()) label.append(" — ").append(ttl);
                    labels.add(label.toString());
                    ids.add(id == null ? "" : id);
                }
            } catch (Throwable ignored) {
            }
            postUi(() -> {
                if (labels.isEmpty() || (labels.size() == 1 && "sub".equals(type))) {
                    Toast.makeText(this, "sub".equals(type)
                            ? "لا مسارات ترجمة في هذا المصدر" : "لا مسارات صوت أخرى",
                            Toast.LENGTH_SHORT).show();
                    return;
                }
                new AlertDialog.Builder(this)
                        .setTitle("sub".equals(type) ? "الترجمة" : "الصوت")
                        .setItems(labels.toArray(new String[0]), (d, which) -> {
                            String id = ids.get(which);
                            executeMpv(() -> mpvView.getMpv().setPropertyString(
                                    "sub".equals(type) ? "sid" : "aid", id));
                            Toast.makeText(this, labels.get(which),
                                    Toast.LENGTH_SHORT).show();
                            showControls();
                        })
                        .show();
            });
        });
    }

    private void togglePause() {
        boolean next = !snapPaused;
        userPaused = next;
        executeMpv(() -> mpvView.getMpv().setPropertyBoolean("pause", next));
        Toast.makeText(this, next ? "أُوقف مؤقتًا" : "يُشغَّل",
                Toast.LENGTH_SHORT).show();
        if (ps.pauseDetails) {
            if (next) {
                status.setVisibility(View.VISIBLE);
                status.setText(title + "\n" + fmtTime(snapPos)
                        + " / " + fmtTime(snapDur));
            } else if (sawProgress) {
                status.setVisibility(View.GONE);
            }
        }
        showControls();
    }

    private void seek(int secs) {
        if (secs < 0 && ps.subOnRewind) {
            subWatermark = snapPos;
            executeMpv(() -> {
                String sid = mpvView.getMpv().getPropertyString("sid");
                if (sid == null || "no".equals(sid)) {
                    mpvView.getMpv().setPropertyString("sid", "auto");
                }
            });
        }
        executeMpv(() -> mpvView.getMpv().command(
                new String[]{"seek", String.valueOf(secs), "relative"}));
    }

    private void cycleSpeed() {
        executeMpv(() -> {
            Double speed = mpvView.getMpv().getPropertyDouble("speed");
            double next = speed == null ? 1.25 : speed >= 2.0 ? 0.75 : speed + 0.25;
            mpvView.getMpv().setPropertyDouble("speed", next);
            postUi(() -> {
                if (speedBtn != null) {
                    speedBtn.setText("السرعة  ×" + (next == Math.floor(next)
                            ? String.valueOf((int) next) : String.valueOf(next)));
                }
                Toast.makeText(this, "السرعة " + next + "×",
                        Toast.LENGTH_SHORT).show();
            });
        });
    }

    private void cycleSubSize() {
        executeMpv(() -> {
            Double size = mpvView.getMpv().getPropertyDouble("sub-font-size");
            double next = size == null ? 64 : size >= 88 ? 40 : size + 12;
            mpvView.getMpv().setPropertyDouble("sub-font-size", next);
            getSharedPreferences("player", MODE_PRIVATE).edit()
                    .putFloat("sub_size", (float) next).apply();
            postUi(() -> Toast.makeText(this, "حجم الترجمة " + (int) next,
                    Toast.LENGTH_SHORT).show());
        });
    }

    private void cycleSubDelay() {
        executeMpv(() -> {
            Double delay = mpvView.getMpv().getPropertyDouble("sub-delay");
            double next = delay == null ? 0.5 : delay >= 2.0 ? -1.0 : delay + 0.5;
            mpvView.getMpv().setPropertyDouble("sub-delay", next);
            getSharedPreferences("player", MODE_PRIVATE).edit()
                    .putFloat("sub_delay", (float) next).apply();
            postUi(() -> Toast.makeText(this, "توقيت الترجمة " + next + " ث",
                    Toast.LENGTH_SHORT).show());
        });
    }

    /** Strip URLs to host only before anything reaches a log (§11.4.14). */
    private static String sanitize(String text) {
        return text.replaceAll("https?://[^\\s/]+\\S*", "https://host/…");
    }

    // ---- audio focus + lifecycle (Mawj §7) ----

    private void requestAudioFocus() {
        try {
            audioManager = (AudioManager) getSystemService(AUDIO_SERVICE);
            AudioManager.OnAudioFocusChangeListener listener = change -> {
                if (change == AudioManager.AUDIOFOCUS_LOSS
                        || change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
                    Log.i(TAG, "player audio focus lost, pausing");
                    userPaused = true;
                    executeMpv(() -> mpvView.getMpv()
                            .setPropertyBoolean("pause", true));
                }
            };
            focusRequest = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                    .setAudioAttributes(new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_MEDIA)
                            .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                            .build())
                    .setOnAudioFocusChangeListener(listener)
                    .build();
            int result = audioManager.requestAudioFocus(focusRequest);
            Log.i(TAG, "player audio focus requested result=" + result);
        } catch (Throwable ignored) {
        }
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
    }

    private void saveProgressThrottled(double pos) {
        long now = System.currentTimeMillis();
        if (now - lastProgressSave < 5000) return;
        lastProgressSave = now;
        saveProgress(pos);
    }

    private void saveProgress(double pos) {
        if (ps.privateViewing) return;
        if (meta.isEmpty() || meta.startsWith("sponsor\t") || pos < 5) return;
        try {
            String[] parts = meta.split("\t", -1);
            if (parts.length < 3) return;
            String json = "{\"id\":\"" + parts[0] + "\",\"typ\":\"" + parts[1]
                    + "\",\"video\":\"" + parts[2] + "\",\"pos\":" + pos
                    + ",\"dur\":" + snapDur + "}";
            File f = new File(getFilesDir(), "progress.json");
            try (FileOutputStream out = new FileOutputStream(f)) {
                out.write(json.getBytes("UTF-8"));
            }
        } catch (Throwable ignored) {
        }
    }

    @Override
    protected void onPause() {
        super.onPause();
        if (!released.get() && !isFinishing() && !isInPictureInPictureMode()) {
            lastProgressSave = 0;
            saveProgress(snapPos);
            if (!snapPaused) {
                userPaused = true;
                executeMpv(() -> mpvView.getMpv().setPropertyBoolean("pause", true));
            }
        }
    }

    @Override
    protected void onStop() {
        super.onStop();
        // Mawj §7: ON_STOP pauses unless in picture-in-picture.
        if (!released.get() && !isInPictureInPictureMode()) {
            userPaused = true;
            executeMpv(() -> mpvView.getMpv().setPropertyBoolean("pause", true));
        }
    }

    @Override
    protected void onDestroy() {
        userStopped = true;
        uiHandler.removeCallbacks(hideControls);
        lastProgressSave = 0;
        saveProgress(snapPos);
        // Mawj releaseMpv order (§11.2): observers off, surface
        // callback off, destroy on the mpv thread, close the thread.
        if (mpvView != null) {
            try {
                if (observer != null) mpvView.getMpv().removeObserver(observer);
                if (logObserver != null) mpvView.getMpv().removeLogObserver(logObserver);
            } catch (Throwable ignored) {
            }
        }
        try {
            if (audioManager != null && focusRequest != null) {
                audioManager.abandonAudioFocusRequest(focusRequest);
            }
        } catch (Throwable ignored) {
        }
        final FalconMpvView view = mpvView;
        try {
            mpvThread.execute(() -> {
                try {
                    if (view != null) view.destroy();
                } catch (Throwable ignored) {
                }
                Log.i(TAG, "player mpv destroyed on mpv thread");
            });
        } catch (Throwable ignored) {
        }
        released.set(true);
        mpvThread.shutdown();
        super.onDestroy();
    }
}
