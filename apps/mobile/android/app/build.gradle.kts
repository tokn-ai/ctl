plugins {
  id("com.android.application")
  id("dev.flutter.flutter-gradle-plugin")
}

android {
  namespace = "ai.tokn.ctl_mobile"
  compileSdk = flutter.compileSdkVersion
  ndkVersion = "29.0.14206865"

  compileOptions {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
  }

  defaultConfig {
    applicationId = "ai.tokn.ctl_mobile"
    minSdk = flutter.minSdkVersion
    targetSdk = flutter.targetSdkVersion
    versionCode = flutter.versionCode
    versionName = flutter.versionName
  }
}

kotlin {
  compilerOptions {
    jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
  }
}

flutter {
  source = "../.."
}

// Flutter selects a single ABI for a device run and multiple ABIs for an APK.
val platforms = providers.gradleProperty("target-platform")
  .orElse("android-arm,android-arm64,android-x64").get()
val ndk = androidComponents.sdkComponents.ndkDirectory
for (mode in listOf("debug", "profile", "release")) {
  val variant = mode.replaceFirstChar { it.uppercase() }
  val nativeDir = layout.buildDirectory.dir("rust/$mode/${platforms.replace(',', '-')}")
  val rust = tasks.register<Exec>("buildRust$variant") {
    workingDir = projectDir.resolve("../..")
    commandLine("bun", "tool/build-rust.mts", "android", mode,
      nativeDir.get().asFile, platforms, ndk.get().asFile)
  }
  android.sourceSets.maybeCreate(mode).jniLibs.srcDir(files(nativeDir).builtBy(rust))
  tasks.matching { it.name == "pre${variant}Build" }.configureEach { dependsOn(rust) }
}
