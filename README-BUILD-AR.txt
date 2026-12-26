حزمة بناء CFP لويندوز

1) ثبّت Rust على Windows 10/11 (Rust 1.96 أو أحدث) من https://rustup.rs/.
2) ثبّت Visual Studio Build Tools مع Desktop development with C++ ومكونات MSVC و Windows SDK.
3) فك ضغط الحزمة كاملة في مجلد عادي.
4) شغّل BUILD-WINDOWS.bat. سيحاول تحميل بيئة MSVC تلقائياً عبر vswhere/vcvars64.
5) عند النجاح ستجد النسخة الجديدة في CFP-runtime\CFP\CFP.exe.

التحديثات في هذه الحزمة:
- إزالة التحذيرات الناتجة عن imports والعناصر غير المستخدمة.
- تسجيل تفاصيل أخطاء Chess.com بدلاً من ترك نص الخطأ غير مستخدم.
- استبدال خاصية Slint المتقادمة rotation-angle بـ transform-rotation.
- تضمين موارد Windows (الأيقونة والـ manifest) باستخدام RC و CVTRES الخاصتين بـ MSVC عند توفرهما.

إذا ظهرت رسالة تفيد بفشل تجميع موارد Windows، تأكد من تثبيت مكون MSVC C++ x64/x86 و Windows SDK، ثم أعد تشغيل BUILD-WINDOWS.bat.

ملاحظة: هذه تعديلات مصدرية. يجب تنفيذ البناء على Windows للتحقق النهائي من نجاح التجميع وظهور الأيقونة.
