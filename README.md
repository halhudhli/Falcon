# Falcon

تطبيق وسائط عربي RTL للتابلت، يُبنى بـ Rust + Slint + طبقة Java رقيقة +
libmpv، دون Kotlin مكتوبة منا. إعادة بناء لوظائف **موج** (المرجع الكامل:
الوظائف والتقسيمات والخلفيات الحية وعمق الصفحات) مضافًا إليها ما ينقصه
من **توفورا** (IPTV وEPG ورياضة وخوادم وسائط)، بهوية Falcon وسقف تصميم
بمستوى موج فأعلى.

**الجودة قبل السرعة.** لا يُعتبر أي إصدار خالصًا إلا بعد عمله على تابلت
المالك نفسه (HONOR MagicPad 3، أندرويد 17). المحاكي بوابة كشف فقط.

## التحميل

رابط ثابت لكل رفعة على `main` بعد نجاح بوابة المحاكي:

https://github.com/halhudhli/Falcon/releases/download/latest-build/Falcon-arm64.apk

**ما تجرّب على التابلت بعد** حتى يؤكد المالك.

## المبادئ

- لا محاكاة ولا بيانات وهمية: سحب فعلي من إضافات Nuvio بحساب المالك.
- المفاتيح تُكتب داخل التطبيق فقط وتُحفظ مشفّرة بمخزن مفاتيح الجهاز
  (Android Keystore). لا مفاتيح مدموجة في ملف التطبيق.
- المشغّل بالمسار الآمن على هذا التابلت: `vo=mediacodec_embed` مع
  `hwdec=mediacodec` ومراقب ملفات مفتوحة، ومفتاح رجوع للمسار القديم.
- داخل التطبيق: عربية فصحى بصيغة المجهول ومعجم مصطلحات موحد.
- مراحل A–H في [docs/ROADMAP.md](docs/ROADMAP.md)؛ لا توسع قبل ثبات الأساس.

## البنية

```
ui/        Slint: theme, strings, components, app (رسم فقط)
src/       Rust: state, sched (سقف خيوط), store (كاش), net/, app, bridge
android/   Java رقيقة: PlayerActivity, SecureStore, ExitReasons, ShareUtil
scripts/   build-apk.sh (بلا Gradle), fetch-fonts.sh, بوابة بروتوكول الإضافات
```

## الترخيص والنسب

Falcon تحت GPL-3.0. الوظائف منقولة وظيفيًا من موج (GPL-3.0) وتوفورا
(`paradox-kush/TuvoraMobile`، GPL-3.0، مبني على Nuvio من NuvioMedia).
التفاصيل في [THIRD_PARTY.md](THIRD_PARTY.md).
