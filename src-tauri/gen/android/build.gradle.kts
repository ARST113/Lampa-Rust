buildscript {
    repositories {
        google()
        mavenCentral()
    }
    dependencies {
        classpath("com.android.tools.build:gradle:9.3.1")
        classpath("org.jetbrains.kotlin:kotlin-gradle-plugin:2.2.10")
    }
}

allprojects {
    repositories {
        // Only the pinned ARX coordinate may resolve from this local directory.
        exclusiveContent {
            forRepository {
                flatDir {
                    name = "arxPinnedBinaries"
                    dirs(rootProject.file("../../../vendor/arx-player/app/libs"))
                }
            }
            filter { includeGroup("local.arx.pinned") }
        }
        google()
        mavenCentral()
    }
}

tasks.register("clean").configure {
    delete("build")
}

