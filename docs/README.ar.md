<div align="center">

<h1><img src="../.github/readme-assets/openresearch.svg" alt="" width="56" align="absmiddle" /> OpenResearch</h1>

إطار التشغيل (harness) ومساحة العمل المحليان أولًا لوكلاء البحث.

<p><em>مشروع من <a href="https://alphaxiv.org"><img src="../.github/readme-assets/alphaxiv.svg" alt="" width="18" height="18" align="absmiddle" /> alphaXiv</a></em></p>

<p>
<a href="https://github.com/alphaXiv/OpenResearch/releases/latest"><img src="https://img.shields.io/github/v/release/alphaXiv/OpenResearch?style=flat-square" alt="أحدث إصدار" /></a>
<a href="https://github.com/alphaXiv/OpenResearch/blob/main/LICENSE"><img src="https://img.shields.io/github/license/alphaXiv/OpenResearch?style=flat-square" alt="الترخيص" /></a>
</p>

<p><a href="../README.md">English</a> · <a href="README.es.md">Español</a> · <a href="README.ko.md">한국어</a> · <a href="README.zh.md">简体中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ru.md">Русский</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.hi.md">हिन्दी</a> · <a href="README.te.md">తెలుగు</a> · <a href="README.ar.md">العربية</a></p>

<p><img src="../.github/readme-assets/openresearch-demo.gif" alt="تطبيق OpenResearch لسطح المكتب: يبحث وكيل في alphaXiv لتشخيص أحد تشغيلات التدريب، ثم يفتح مخططاته في Trackio وأشكال نتائجه" width="680" /></p>

<hr />

<p>سواء كنت تبحث عن مساعد بحث أو أداة تُجري الأبحاث ذاتيًا، سيسرّع OpenResearch عملك. أطلق وكلاء بحث قادرين على مراجعة الأدبيات، وتطوير الفرضيات، وتشغيل التجارب، وإنتاج مُخرَجات البحث.</p>

<p>
<a href="https://openresearch.sh/dl/macos?src=github"><picture><source media="(prefers-color-scheme: dark)" srcset="../.github/readme-assets/download-macos-dark.svg"><img src="../.github/readme-assets/download-macos.svg" alt="تنزيل OpenResearch لنظام macOS" width="220" height="44" /></picture></a>
<a href="https://openresearch.sh/dl/windows?src=github"><picture><source media="(prefers-color-scheme: dark)" srcset="../.github/readme-assets/download-windows-dark.svg"><img src="../.github/readme-assets/download-windows.svg" alt="تنزيل OpenResearch لنظام Windows (الإصدار التجريبي)" width="220" height="44" /></picture></a>
<a href="https://openresearch.sh/dl/linux_x64?src=github"><picture><source media="(prefers-color-scheme: dark)" srcset="../.github/readme-assets/download-linux-dark.svg"><img src="../.github/readme-assets/download-linux.svg" alt="تنزيل OpenResearch لنظام Linux" width="220" height="44" /></picture></a>
</p>

<p>
<a href="https://openresearch.sh/docs"><img src="../.github/readme-assets/action-documentation.svg" alt="التوثيق" width="132" height="24" /></a><img src="../.github/readme-assets/action-separator.svg" alt=" · " width="12" height="24" />
<a href="https://github.com/alphaXiv/OpenResearch/releases"><img src="../.github/readme-assets/action-releases.svg" alt="الإصدارات" width="78" height="24" /></a>
</p>

<p><sub>يتطلب التطبيق macOS 11 أو أحدث · يتطلب الإصدار التجريبي لنظام Windows تثبيت <a href="https://gitforwindows.org">Git for Windows</a> · يحتاج تطبيق <a href="https://openresearch.sh/docs/install">Linux</a> إلى glibc 2.35 أو أحدث</sub></p>

<p><a href="https://trendshift.io/repositories/89363"><img src="https://trendshift.io/api/badge/repositories/89363" alt="GitHub Trending: #1 Repository of the Day" width="250" height="55" /></a>
<a href="https://trendshift.io/repositories/89363?utm_source=trendshift-badge&amp;utm_medium=badge&amp;utm_campaign=badge-trendshift-89363" target="_blank" rel="noopener noreferrer"><img src="https://trendshift.io/api/badge/trendshift/repositories/89363/daily?language=Rust" alt="alphaXiv/OpenResearch | Trendshift" width="250" height="55" /></a></p>

</div>

<div dir="rtl">

## البدء

**نوصي باستخدام تطبيق OpenResearch لسطح المكتب.** نزّله لمنصتك:

- لنظام [macOS](https://openresearch.sh/dl/macos?src=github)
- لنظام [Windows (الإصدار التجريبي)](https://openresearch.sh/dl/windows?src=github)
- لنظام Linux: [x86_64](https://openresearch.sh/dl/linux_x64?src=github) · [ARM64](https://openresearch.sh/dl/linux_arm64?src=github)

<details>
<summary>هل تفضّل واجهة سطر الأوامر (CLI) المستقلة؟ ثبّتها على macOS أو Linux</summary>

```sh
curl -LsSf https://openresearch.sh/install.sh | sh
orx up
```

يفتح `orx up` لوحة التحكم المحلية على العنوان `http://127.0.0.1:4791`.

يمكنك أيضًا تثبيت `orx` في طرفيتك من تطبيق سطح المكتب عبر
الإعدادات ← التحديثات ← **تثبيت أمر `orx`**.

</details>

أنشئ حسابًا على [openresearch.sh](https://openresearch.sh) لتلقي التحديثات عبر البريد الإلكتروني
واستخدام حوسبة OpenResearch المُدارة.

## كيف يعمل

**استخدم وكيل البرمجة المفضل لديك.** يعمل OpenResearch مباشرةً مع <img src="../.github/readme-assets/claude.svg" alt="" width="18" height="18" align="texttop" /> Claude Code
و<img src="../.github/readme-assets/codex.svg" alt="" width="18" height="18" align="texttop" /> Codex
و<img src="../.github/readme-assets/opencode.svg" alt="" width="18" height="18" align="texttop" /> OpenCode
و<img src="../.github/readme-assets/grok-build.svg" alt="" width="18" height="18" align="texttop" /> Grok Build
و<img src="../.github/readme-assets/antigravity.svg" alt="" width="18" height="18" align="texttop" /> Google Antigravity.
يمكنك أيضًا [استخدام نموذج محلي](https://openresearch.sh/docs/agents) مع OpenCode عبر
<img src="../.github/readme-assets/lmstudio.svg" alt="" width="18" height="18" align="texttop" /> LM Studio
أو <img src="../.github/readme-assets/omlx.svg" alt="" width="18" height="18" align="texttop" /> oMLX
أو <img src="../.github/readme-assets/rapid-mlx.svg" alt="" width="18" height="18" align="texttop" /> Rapid-MLX
أو <img src="../.github/readme-assets/ollama.svg" alt="" width="18" height="18" align="texttop" /> Ollama أو نقطة نهاية مخصصة.

**أسِّس فرضيات البحث على أحدث الأدبيات.** يتكامل OpenResearch مع <img src="../.github/readme-assets/alphaxiv.svg" alt="" width="18" height="18" align="absmiddle" /> alphaXiv و<img src="../.github/readme-assets/biorxiv.svg" alt="" width="18" height="18" align="absmiddle" /> bioRxiv و<img src="../.github/readme-assets/pubmed.svg" alt="" width="18" height="18" align="absmiddle" /> PubMed، ليتمكن الوكلاء من العثور على الأوراق البحثية ذات الصلة، وتطوير فرضيات مستنيرة، وربط تجاربهم بالأبحاث القائمة.

**اختر موارد الحوسبة.** شغّل التجارب محليًا أو استخدم SSH
أو Slurm
أو <img src="../.github/readme-assets/kubernetes.svg" alt="" width="18" height="18" align="texttop" /> Kubernetes
أو <img src="../.github/readme-assets/modal.svg" alt="" width="18" height="18" align="texttop" /> Modal
أو <img src="../.github/readme-assets/thinking-machines.svg" alt="" width="18" height="18" align="texttop" /> Tinker
أو <img src="../.github/readme-assets/ray.svg" alt="" width="18" height="18" align="texttop" /> Ray
أو <img src="../.github/readme-assets/huggingface.svg" alt="" width="18" height="18" align="texttop" /> Hugging Face Jobs
أو حوسبة OpenResearch المُدارة.

**امنح الوكلاء ذاكرة تشمل كل التجارب.** يسجّل OpenResearch كل تجربة في قاعدة بيانات SQL محلية ويحتفظ بسجلاتها وشيفرتها
ومُخرَجاتها على جهازك، ليتمكن الوكلاء من
التعلّم من النتائج السابقة وتحديد ما يجربونه تاليًا. ويجعل تطبيق سطح المكتب
من السهل رؤية ما أنجزه وكلاؤك وفحص الأدلة التي تستند إليها كل نتيجة.

**احتفظ بأبحاثك وبملكيتها.** شغّل كل شيء محليًا بالكامل. لا نجمع شيفرتك ولا سجلات تتبّع الوكلاء (agent traces). تبقى مشاريعك،
ومحادثاتك، وتجاربك، وسجلاتك، ومُخرَجاتك على جهازك، تحت
سيطرتك.

## تحليلات الاستخدام

ترسل الإصدارات الرسمية في الخلفية أحداثًا عامة غير تفصيلية لتحليلات المنتج وملاحظات مفصّلة من الوكلاء، وكلها مرتبطة بمعرّف
تثبيت عشوائي. هذا الإرسال مفعّل افتراضيًا ويمكنك إيقافه. لا يتم جمع شيفرتك أو موجّهاتك أو محتويات الملفات أو مساراتها،
أو أسماء المستودعات أو رموز الوصول (tokens) أو البريد الإلكتروني أو معرّفات المشاريع والتجارب. تُستخدم أعداد مجهّلة الهوية للرموز (tokens) والرسائل لمعرفة
النماذج المستخدمة في OpenResearch، ويمكن الاطلاع عليها على https://openresearch.sh/rankings. تُرسل تقارير ملاحظات الوكلاء للإبلاغ عن
الأخطاء، وطلب الميزات، والتعبير عن أوجه الاستياء العامة من OpenResearch. يتلقى الوكلاء
تعليمات بتنقية التقارير لاستبعاد أي معلومات حساسة تتعلق بأبحاثك أو شيفرتك.

يمكنك إيقاف كل تحليلات الاستخدام وملاحظات الوكلاء من إعدادات
تطبيق سطح المكتب أو باستخدام `orx telemetry off`.

</div>
