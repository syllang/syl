organization := "org.syllang"
name := "syltest"
version := "0.1.0"
scalaVersion := "3.3.4"

scalacOptions ++= Seq(
  "-deprecation",
  "-feature",
  "-unchecked"
)

libraryDependencies ++= Seq(
  "tools.jackson.core" % "jackson-databind" % "3.1.2",
  "org.scalameta" %% "munit" % "1.0.3" % Test
)

Test / parallelExecution := false
