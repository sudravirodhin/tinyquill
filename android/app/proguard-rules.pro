# Keep JNI bridge class and all native methods intact
-keep class com.sudravirodhin.tinyquill.nativebridge.TinyQuillNative {
    *;
}
-keep class com.sudravirodhin.tinyquill.nativebridge.** {
    *;
}

# Keep kotlinx.serialization DTOs and generated serializers
-keepattributes *Annotation*, InnerClasses
-dontnote kotlinx.serialization.AnnotationsKt
-keepclassmembers class kotlinx.serialization.json.** {
    *** Companion;
}
-keepclasseswithmembers class kotlinx.serialization.json.** {
    kotlinx.serialization.KSerializer serializer(...);
}
-keep,includedescriptorclasses class com.sudravirodhin.tinyquill.nativebridge.**$$serializer { *; }
-keepclassmembers class com.sudravirodhin.tinyquill.nativebridge.** {
    *** Companion;
}
-keepclasseswithmembers class com.sudravirodhin.tinyquill.nativebridge.** {
    kotlinx.serialization.KSerializer serializer(...);
}
